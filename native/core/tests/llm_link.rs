//! The core's port to an LLM and the rules that ask it during a tick (#428): `llm` and
//! `rules::llm_runtime`, through `PlainRun::set_llm`.
//!
//! The worlds are `tick_core.json`'s (`support/load.rs`). A fake link answers each task with a
//! choice it allows; the limits are opened (everyone eligible, no caps) so that each world asks.
//! - The port: a task and a reply as JSON, the limits, the check of an answer, the tape's entries.
//! - Offline, nothing is asked and nothing of the world changes: the Run is the Run without a link.
//! - With a link, the rules write the priorities, their own state and the events the answers
//!   chose, and keep one tape entry a call, without the model's free text. An answer that does not
//!   fit its schema is the fallback.
//! - A tape answers the same Run again without the link (`Replay`); a call that is not the tape's
//!   next, or past its end, stops the tick.
//! - A stored Run keeps the tape in its `llm_tape` pieces; a seek restores a saved point and
//!   computes the ticks after it from the tape.
//! - A stored Run keeps how it was linked in its "llm_link" lines (#628, #629): a seek links the Run
//!   the same way, also where it has asked nothing yet. One of format v6, which has no such line,
//!   is linked where it kept a tape, as the host says.
//!
//! The port behind Python's `LLMRouter` (`PlainRun.set_llm`) is
//! `tests/integration/test_plain_run_llm.py`'s.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

use serde_json::{json, Value};
use sheltersim_core::compute::{Replaying, Seeker};
use sheltersim_core::error::{Error, Result};
use sheltersim_core::events::EventStatus;
use sheltersim_core::llm::{self, check_answer, Entry, Limits, Linked, LlmLink, Offline, Replay, Reply, Task, REPLAY_MISMATCH, REPLAY_MISSING};
use sheltersim_core::model_version;
use sheltersim_core::plain::PlainRun;
use sheltersim_core::run_store::{records, Chain, Journal, Line, Next, RecordKind, RunWriter, Schedule, Storing, FORMAT, FORMAT_V6};
use sheltersim_core::value::V;
use sheltersim_core::world::WorldCell;

use crate::support::load;

/// Everyone eligible, no cap and no cooldown.
const OPEN: &[u8] =
    br#"{"social":{"stress_threshold":0.0,"cooldown_minutes":0,"global_per_day":1000,"per_agent_per_day":1000},"priority":{"stress_threshold":0.0,"global_per_day":1000}}"#;

/// What a fake link was asked, shared with the test.
type Asked = Rc<RefCell<Vec<Task>>>;

/// Answers each task with the first choice it allows (a priority of 1), or with `text` where given.
struct Fake {
    asked: Asked,
    text: Option<String>,
}

impl Fake {
    fn new() -> (Self, Asked) {
        let asked = Asked::default();
        (Self { asked: Rc::clone(&asked), text: None }, asked)
    }
}

impl LlmLink for Fake {
    fn complete(&mut self, task: &Task) -> Result<Reply> {
        self.asked.borrow_mut().push(task.clone());
        let input: Value = serde_json::from_str(&task.input_text).unwrap();
        let text = self.text.clone().unwrap_or_else(|| match task.task {
            llm::SUPPORT_PRIORITY => r#"{"priority":1,"rationale":"call me at someone@example.com"}"#.to_owned(),
            llm::SOCIAL_SUPPORT_REQUEST => r#"{"action":"offer_reassurance"}"#.to_owned(),
            _ => json!({"event_id": input["event_id"], "action": input["allowed_choices"][0], "reason_short": input["reason_codes"][0]}).to_string(),
        });
        Ok(Reply {
            text,
            outcome: "recorded".to_owned(),
            fallback_used: false,
            cache_hit: false,
            model_id: Some("claude-haiku-test".to_owned()),
            estimated_cost_usd: 0.0125,
            api_request_count: 1,
            input_tokens: 10,
            output_tokens: 5,
        })
    }
}

fn run_of(name: &str) -> PlainRun {
    PlainRun::of_entry(&load::entry("tick_core", name)).unwrap()
}

/// The world `name` to its end with `link` (none: no LLM).
fn run_to_end(name: &str, link: Option<Box<dyn LlmLink>>, limits: &[u8]) -> PlainRun {
    let mut run = run_of(name);
    if let Some(link) = link {
        run.set_llm(link, Limits::from_json(limits).unwrap()).unwrap();
    }
    let ticks = run.duration().unwrap() as u64;
    assert_eq!(run.advance(ticks).unwrap(), ticks);
    run
}

/// The applied `social_interaction` events the social policy scheduled from an answer (their
/// provenance has the task's `input_hash`), in the Run's log: each one's payload and provenance.
fn social_interactions(run: &PlainRun) -> Vec<(Value, Value)> {
    run.loaded
        .cell
        .with(|world| {
            let ids: Vec<String> = {
                let log = world.log().unwrap();
                log.positions_of_type("social_interaction").iter().map(|index| log.event_id_at(*index).unwrap().to_owned()).collect()
            };
            ids.iter()
                .filter_map(|id| {
                    let logged = sheltersim_core::load::find_record(world, id).unwrap().unwrap();
                    let json = |value: &V| serde_json::from_slice::<Value>(&value.to_json().unwrap()).unwrap();
                    let provenance = json(&logged.event.provenance);
                    (logged.status == EventStatus::Applied && provenance.get("input_hash").is_some()).then(|| (json(&logged.event.payload), provenance))
                })
                .collect()
        })
        .unwrap()
}

fn namespace(run: &PlainRun, name: &str) -> Option<Value> {
    run.loaded.cell.with(|world| world.slots.try_value(name).unwrap().map(|value| serde_json::from_slice(&value.to_json().unwrap()).unwrap())).unwrap()
}

fn task() -> Task {
    Task {
        task: llm::SOCIAL_SUPPORT_REQUEST,
        stage: llm::STAGE_RUNTIME,
        prompt_version: "event-triggered-social-v2".to_owned(),
        schema_version: 1,
        input_text: r#"{"minute":3,"note":"避難所"}"#.to_owned(),
        state_hash: "ab".repeat(32),
        output_schema: V::from_json(&json!({
            "type": "object",
            "properties": {"action": {"type": "string", "enum": ["offer_reassurance", "no_interaction"]}, "rationale": {"type": "string", "maxLength": 4}},
            "required": ["action"],
            "additionalProperties": false,
        }))
        .unwrap(),
        fallback_text: r#"{"action":"no_interaction"}"#.to_owned(),
        max_output_tokens: 24,
        input_byte_limit: None,
    }
}

#[test]
fn a_task_and_a_reply_cross_the_port_as_json() {
    let task = task();
    let document: Value = serde_json::from_slice(&task.to_json().unwrap()).unwrap();
    let mut keys: Vec<&str> = document.as_object().unwrap().keys().map(String::as_str).collect();
    keys.sort_unstable();
    assert_eq!(keys, ["fallback_text", "input_text", "max_output_tokens", "output_schema", "prompt_version", "schema_version", "stage", "state_hash", "task"]);
    assert_eq!(document["input_text"], task.input_text);
    // Python's `LLMTask.input_hash`: the sha256 of `json.dumps(input_text, ensure_ascii=False)`.
    let quoted = serde_json::to_string(&task.input_text).unwrap();
    assert_eq!(task.input_hash(), sheltersim_core::checkpoint::sha256_hex(quoted.as_bytes()));
    let reply = task.fallback("offline");
    assert_eq!(Reply::from_json(&reply.to_json().unwrap()).unwrap(), reply);
    assert_eq!(reply.text, task.fallback_text);
    let full: Value = serde_json::from_slice(&reply.to_json().unwrap()).unwrap();
    let edited = |edit: &dyn Fn(&mut Value)| {
        let mut value = full.clone();
        edit(&mut value);
        Reply::from_json(&serde_json::to_vec(&value).unwrap()).map_err(|error| error.to_string())
    };
    assert_eq!(edited(&|value| drop(value.as_object_mut().unwrap().remove("outcome"))).unwrap_err(), "an LLM link's reply: outcome is not a string");
    assert_eq!(edited(&|value| value["prompt"] = json!("no")).unwrap_err(), "an LLM link's reply: an unknown field prompt");
    assert_eq!(edited(&|value| value["input_tokens"] = json!(-1)).unwrap_err(), "an LLM link's reply: input_tokens is not a count");
    assert_eq!(edited(&|value| value["estimated_cost_usd"] = json!(-0.5)).unwrap_err(), "an LLM link's reply: estimated_cost_usd is not a cost");
    assert_eq!(edited(&|value| value["model_id"] = json!("m")).unwrap().model_id.as_deref(), Some("m"));
    assert_eq!(Reply::from_json(b"[]").unwrap_err().to_string(), "an LLM link's reply: not an object");
    assert_eq!(Reply::from_json(b"{").unwrap_err().to_string(), "an LLM link's reply: not JSON");
}

#[test]
fn an_answer_is_read_against_its_schema() {
    let schema = task().output_schema;
    assert_eq!(check_answer(r#"{"action":"offer_reassurance"}"#, &schema), Some(json!({"action": "offer_reassurance"})));
    assert!(check_answer(r#"{"action":"no_interaction","rationale":"abcd"}"#, &schema).is_some());
    for refused in [
        "",
        "  ",
        "not json",
        r#"{"action":"run this code"}"#,
        r#"{"action":"no_interaction","extra":1}"#,
        r#"{"rationale":"ab"}"#,
        r#"{"action":"no_interaction","rationale":"abcde"}"#,
        r#"{"action":1}"#,
        r#"["no_interaction"]"#,
    ] {
        assert_eq!(check_answer(refused, &schema), None, "{refused}");
    }
    let priority = V::from_json(&json!({
        "type": "object",
        "properties": {"priority": {"type": "integer", "enum": [0, 1]}},
        "required": ["priority"],
        "additionalProperties": false,
    }))
    .unwrap();
    assert!(check_answer(r#"{"priority":1}"#, &priority).is_some());
    for refused in [r#"{"priority":1.0}"#, r#"{"priority":2}"#, r#"{"priority":true}"#, r#"{"priority":"1"}"#] {
        assert_eq!(check_answer(refused, &priority), None, "{refused}");
    }
}

#[test]
fn the_limits_are_the_models_unless_set_and_checked() {
    let limits = Limits::default();
    assert_eq!((limits.social.stress_threshold, limits.social.cooldown_minutes, limits.social.per_agent_per_day), (0.65, 240, 3));
    assert_eq!((limits.social.global_per_day, limits.social.event_delay_minutes, limits.social.complaint_wait_minutes), (4, 1, 30));
    assert_eq!((limits.priority.stress_threshold, limits.priority.global_per_day), (0.65, 4));
    assert_eq!(Limits::from_json(b"{}").unwrap(), limits);
    let set = Limits::from_json(br#"{"social":{"cooldown_minutes":5},"priority":{"global_per_day":2}}"#).unwrap();
    assert_eq!((set.social.cooldown_minutes, set.priority.global_per_day, set.social.global_per_day), (5, 2, 4));
    for (raw, text) in [
        (&br#"{"social":{"stress_threshold":1.5}}"#[..], "social stress threshold must be in 0..1"),
        (br#"{"social":{"event_delay_minutes":0}}"#, "social cooldown must be non-negative and delays positive"),
        (br#"{"social":{"global_per_day":0}}"#, "social daily request caps must be positive"),
        (br#"{"priority":{"stress_threshold":-0.1}}"#, "support priority stress threshold must be in 0..1"),
        (br#"{"priority":{"global_per_day":0}}"#, "support priority daily cap must be positive"),
        (br#"{"social":{"budget":1}}"#, "the LLM's limits have no social.budget"),
        (br#"{"social":{"cooldown_minutes":"5"}}"#, "the LLM's limit social.cooldown_minutes is not an int"),
    ] {
        assert_eq!(Limits::from_json(raw).unwrap_err().to_string(), text);
    }
}

/// Offline, the rules ask nothing and write nothing of the world: the Run is the Run without a
/// link, the samples too.
#[test]
fn an_offline_link_changes_nothing_of_the_world() {
    for name in ["generated", "small_replay"] {
        let without = run_to_end(name, None, b"{}");
        let offline = run_to_end(name, Some(Box::new(Offline)), b"{}");
        assert_eq!(offline.digests().unwrap(), without.digests().unwrap(), "{name}");
        assert_eq!(offline.host.metrics_digest(), without.host.metrics_digest(), "{name}");
        assert_eq!(offline.llm_calls(), 0);
        assert!(social_interactions(&offline).is_empty(), "{name}");
        for state in ["social_runtime_v1", "support_priority_runtime_v1", "llm"] {
            assert_eq!(namespace(&offline, state), None, "{name}: {state}");
        }
    }
}

/// With a link the rules ask, and write what the answers chose: the priorities, their own state,
/// the events of the actions. One tape entry a call, in order, without the model's free text.
#[test]
fn the_rules_ask_the_link_and_write_what_it_answered() {
    let (fake, asked) = Fake::new();
    let mut run = run_to_end("generated", Some(Box::new(fake)), OPEN);
    let without = run_to_end("generated", None, b"{}");
    assert_ne!(run.digests().unwrap(), without.digests().unwrap());
    let asked = asked.borrow();
    assert_eq!(run.llm_calls(), asked.len() as u64);
    let mut kinds = BTreeMap::new();
    for task in asked.iter() {
        *kinds.entry(task.prompt_version.as_str()).or_insert(0usize) += 1;
        assert_eq!(task.stage, "runtime");
        assert!(check_answer(&task.fallback_text, &task.output_schema).is_some(), "{}", task.fallback_text);
        // The input is canonical JSON.
        let value: Value = serde_json::from_str(&task.input_text).unwrap();
        assert_eq!(V::from_json(&value).unwrap().to_json().unwrap(), task.input_text.as_bytes());
    }
    assert_eq!(kinds.keys().copied().collect::<Vec<_>>(), ["event-triggered-social-v2", "event-triggered-social-v2-complaint_response", "support-priority-v2"]);
    // Every social answer chose an action, and each was applied: a support request's
    // (`offer_reassurance`), a complaint's (its first choice).
    let applied = social_interactions(&run);
    let mut actions = BTreeMap::new();
    for (payload, provenance) in &applied {
        *actions.entry(payload["action"].as_str().unwrap().to_owned()).or_insert(0usize) += 1;
        assert_eq!(provenance["input_hash"].as_str().unwrap().len(), 64);
        assert_eq!(provenance["model_id"], "claude-haiku-test");
    }
    assert_eq!(actions.get("offer_reassurance"), Some(&kinds["event-triggered-social-v2"]));
    assert_eq!(applied.len(), kinds["event-triggered-social-v2"] + kinds["event-triggered-social-v2-complaint_response"]);
    // The rules' state.
    let social = namespace(&run, "social_runtime_v1").unwrap();
    let social_calls = kinds["event-triggered-social-v2"] + kinds["event-triggered-social-v2-complaint_response"];
    assert_eq!(social["decision_count"], social_calls);
    assert_eq!(social["attempts_by_day"]["0"], social_calls);
    let priority = namespace(&run, "support_priority_runtime_v1").unwrap();
    assert_eq!(priority, json!({"attempts_by_day": {"0": kinds["support-priority-v2"]}, "schema_version": 1, "skipped_by_reason": {}}));
    let priorities = namespace(&run, "llm").unwrap();
    let priorities = priorities["support_priorities"].as_object().unwrap();
    assert_eq!(priorities.len(), kinds["support-priority-v2"]);
    assert!(priorities.values().all(|priority| priority == 1));
    // The tape: one entry a call, the free text of a priority kept empty.
    let tape = run.take_tape();
    assert_eq!(tape.len(), asked.len());
    assert!(run.take_tape().is_empty());
    for (raw, task) in tape.iter().zip(asked.iter()) {
        let entry = Entry::from_json(raw).unwrap();
        assert!(entry.is_of(task));
        assert!(!String::from_utf8_lossy(raw).contains("example.com"));
        assert_eq!((entry.reply.outcome.as_str(), entry.reply.fallback_used), ("recorded", false));
        if task.task == llm::SUPPORT_PRIORITY {
            assert_eq!(entry.reply.text, r#"{"priority":1,"rationale":""}"#);
        }
    }
    // The same Run again gives the same world and the same tape.
    let (fake, _) = Fake::new();
    let mut again = run_to_end("generated", Some(Box::new(fake)), OPEN);
    assert_eq!(again.digests().unwrap(), run.digests().unwrap());
    assert_eq!(again.take_tape(), tape);
}

/// The model's limits hold back what the open ones let through: a day's calls of each rule are at
/// most 4, and each skip of the priority is counted by its reason.
#[test]
fn the_models_limits_bound_the_calls() {
    let (fake, asked) = Fake::new();
    let run = run_to_end("small_replay", Some(Box::new(fake)), b"{}");
    let asked = asked.borrow();
    let priorities = asked.iter().filter(|task| task.task == llm::SUPPORT_PRIORITY).count();
    assert!(priorities <= 4, "{priorities}");
    let state = namespace(&run, "support_priority_runtime_v1").unwrap();
    assert_eq!(state["attempts_by_day"].get("0").and_then(Value::as_u64).unwrap_or(0), priorities as u64);
    let skipped: i64 = state["skipped_by_reason"].as_object().unwrap().values().map(|count| count.as_i64().unwrap()).sum();
    assert!(skipped > 0);
    let social = asked.iter().filter(|task| task.task != llm::SUPPORT_PRIORITY).count();
    assert!(social <= 4, "{social}");
}

/// An answer that does not fit its schema is the task's fallback, whatever the link said: the call
/// is counted, and nothing is scheduled.
#[test]
fn an_answer_that_does_not_fit_is_the_fallback() {
    let (mut fake, asked) = Fake::new();
    fake.text = Some(r#"{"action":"run this code","priority":"urgent"}"#.to_owned());
    let mut run = run_to_end("generated", Some(Box::new(fake)), OPEN);
    let asked = asked.borrow();
    let social = asked.iter().filter(|task| task.task != llm::SUPPORT_PRIORITY).count();
    assert!(social > 0);
    assert_eq!(namespace(&run, "social_runtime_v1").unwrap()["decision_count"], social);
    assert!(social_interactions(&run).is_empty());
    for raw in run.take_tape() {
        let entry = Entry::from_json(&raw).unwrap();
        assert_eq!((entry.reply.outcome.as_str(), entry.reply.fallback_used), ("invalid_output", true));
        assert!(!String::from_utf8_lossy(&raw).contains("run this code"));
    }
    let priorities = namespace(&run, "llm").unwrap();
    assert!(priorities["support_priorities"].as_object().unwrap().values().all(|priority| priority == 0));
}

/// The typed `social_interaction` events a Run logged, by interaction type: how many applied, and
/// the texts of the ones that failed.
fn typed_outcomes(run: &PlainRun) -> BTreeMap<String, (usize, Vec<String>)> {
    run.loaded
        .cell
        .with(|world| {
            let log = world.log().unwrap();
            let mut outcomes: BTreeMap<String, (usize, Vec<String>)> = BTreeMap::new();
            for &index in log.positions_of_type("social_interaction") {
                let logged = log.record(index).unwrap().unwrap();
                let payload: Value = serde_json::from_slice(&logged.event.payload.to_json().unwrap()).unwrap();
                let Some(kind) = payload.get("interaction_type").and_then(Value::as_str) else {
                    continue;
                };
                let entry = outcomes.entry(kind.to_owned()).or_default();
                match logged.status {
                    EventStatus::Applied => entry.0 += 1,
                    EventStatus::Failed => entry.1.push(logged.detail.as_deref().unwrap_or_default().to_owned()),
                    // The people moved apart before the event was due, which a longer delay makes
                    // likelier.
                    EventStatus::Suppressed => {}
                }
            }
            outcomes
        })
        .unwrap()
}

/// A typed interaction a contact set off answers that contact whatever the delay of the social
/// events (`social.event_delay_minutes`, which the limits take when positive): with a delay of 2
/// or 5 minutes, a cooperation applies as it does with the model's 1 minute, and none fails for
/// its contact (#645). `information_events.rs` has the same of an information reaction's rule.
#[test]
fn a_typed_interaction_answers_its_contact_whatever_the_delay() {
    for delay in [1, 2, 5] {
        let mut run = PlainRun::of_entry(&load::entry("rumor_texts", "rumor")).unwrap();
        let limits = format!(
            r#"{{"social":{{"stress_threshold":0.0,"cooldown_minutes":0,"global_per_day":1000,"per_agent_per_day":1000,"event_delay_minutes":{delay}}},"priority":{{"stress_threshold":0.0,"global_per_day":1000}}}}"#
        );
        let (fake, _) = Fake::new();
        run.set_llm(Box::new(fake), Limits::from_json(limits.as_bytes()).unwrap()).unwrap();
        let ticks = (run.duration().unwrap() - run.minute().unwrap()) as u64;
        assert_eq!(run.advance(ticks).unwrap(), ticks);
        let outcomes = typed_outcomes(&run);
        let (applied, failed) = outcomes.get("cooperation").cloned().unwrap_or_default();
        assert!(applied > 0, "delay {delay}: no cooperation applied: {outcomes:?}");
        assert!(failed.is_empty(), "delay {delay}: {applied} applied, and failed: {failed:?}");
    }
}

/// The contact gate (`dispatch::consider_contact`) asks for a cooperation between two people of
/// one current household (the presence ledger's `household_id`), and the cooperation the policy
/// then considers is of that household too: two people whose profiles' groups differ and whose
/// presence records are of one household (as a `reunite` of `population_presence` writes them) are
/// asked about, as two of one household from the start are (#646).
#[test]
fn a_cooperation_is_of_the_current_household_the_contact_gate_read() {
    use sheltersim_core::host::{Holding, Host};
    use sheltersim_core::row::ValueRow;
    use sheltersim_core::rules::population::PRESENCE;
    use sheltersim_core::rules::population_lifecycle::household_of;

    let (fake, asked) = Fake::new();
    let mut run = run_of("generated");
    run.set_llm(Box::new(fake), Limits::from_json(OPEN).unwrap()).unwrap();
    // A002 (profile group H000002) joins A001's household H000001, as a reunite writes it.
    run.loaded
        .cell
        .with(|world| {
            let mut presence = world.row_mut::<ValueRow>(PRESENCE).unwrap();
            let V::Map(state) = &mut presence.0 else { panic!("the presence state is not a dict") };
            let Some(V::Map(people)) = state.get_mut("people") else { panic!("no people") };
            let Some(V::Map(person)) = people.get_mut("A002") else { panic!("no A002") };
            person.insert(std::sync::Arc::from("household_id"), V::Str(std::sync::Arc::from("H000001")));
        })
        .unwrap();
    // What the gate reads: one household, one zone, the stress at the (open) threshold.
    let (households, groups, zones) = run
        .loaded
        .cell
        .with(|world| {
            let holding = Holding::of_world(world).unwrap();
            let presence = holding.held(PRESENCE, "the world holds another presence state");
            let households = (household_of(world, &presence, "A001").unwrap(), household_of(world, &presence, "A002").unwrap());
            let rows = world.rows().unwrap();
            let (first, second) = (rows.agents.get("A001").unwrap(), rows.agents.get("A002").unwrap());
            (households, (first.profile.group_id.clone(), second.profile.group_id.clone()), (first.zone_id.clone(), second.zone_id.clone()))
        })
        .unwrap();
    assert_eq!(households.0.as_deref(), Some("H000001"));
    assert_eq!(households.0, households.1, "the gate sees one household");
    assert_ne!(groups.0, groups.1, "the profiles' groups differ");
    assert_eq!(zones.0, zones.1);
    // Two of one household from the start (A003, A004) are asked about.
    run.host.consider_cooperation("A003", "A004", "contact-control").unwrap();
    assert_eq!(asked.borrow().len(), 1, "the control pair is asked about");
    // The reunited pair the gate passed is asked about too.
    run.host.consider_cooperation("A001", "A002", "contact-reunited").unwrap();
    assert_eq!(asked.borrow().len(), 2, "the reunited household the gate passed is not asked about");
    // Two of one profile group whose presence records are of two households (a `split`) are not:
    // the gate does not ask for them either.
    run.loaded
        .cell
        .with(|world| {
            let mut presence = world.row_mut::<ValueRow>(PRESENCE).unwrap();
            let V::Map(state) = &mut presence.0 else { panic!("the presence state is not a dict") };
            let Some(V::Map(people)) = state.get_mut("people") else { panic!("no people") };
            let Some(V::Map(person)) = people.get_mut("A004") else { panic!("no A004") };
            person.insert(std::sync::Arc::from("household_id"), V::Str(std::sync::Arc::from("H-apart")));
        })
        .unwrap();
    run.host.consider_cooperation("A003", "A004", "contact-apart").unwrap();
    assert_eq!(asked.borrow().len(), 2, "two people of two households are asked about");
}

/// A tape answers the same Run again without asking anyone (`Replay`): the same world and the same
/// tape. A call that is not the tape's next stops the tick, and so does one past its end, unless a
/// link goes on from there (`Replay::then`).
#[test]
fn a_tape_answers_the_same_run_again_without_the_link() {
    let (fake, _) = Fake::new();
    let mut recorded = run_to_end("generated", Some(Box::new(fake)), OPEN);
    let tape = recorded.take_tape();
    let mut replayed = run_to_end("generated", Some(Box::new(Replay::new(&tape, false).unwrap())), OPEN);
    assert_eq!(replayed.digests().unwrap(), recorded.digests().unwrap());
    assert_eq!(replayed.host.metrics_digest(), recorded.host.metrics_digest());
    assert_eq!(replayed.take_tape(), tape);

    let stopped = |link: Replay| -> String {
        let mut run = run_of("generated");
        run.set_llm(Box::new(link), Limits::from_json(OPEN).unwrap()).unwrap();
        let ticks = run.duration().unwrap() as u64;
        run.advance(ticks).unwrap_err().error.to_string()
    };
    // Past the end.
    let half = &tape[..tape.len() / 2];
    assert_eq!(stopped(Replay::new(half, false).unwrap()), REPLAY_MISSING);
    // Not the next entry: another state.
    let mut other: Vec<Vec<u8>> = tape.clone();
    let mut entry: Value = serde_json::from_slice(&other[3]).unwrap();
    entry["state_hash"] = json!("0".repeat(64));
    other[3] = serde_json::to_vec(&entry).unwrap();
    assert_eq!(stopped(Replay::new(&other, false).unwrap()), REPLAY_MISMATCH);
    // Past the end, a link goes on.
    let (fake, asked) = Fake::new();
    let mut continued = run_to_end("generated", Some(Box::new(Replay::new(half, false).unwrap().then(Box::new(fake)))), OPEN);
    assert_eq!(continued.digests().unwrap(), recorded.digests().unwrap());
    assert_eq!(asked.borrow().len(), tape.len() - half.len());
    assert_eq!(continued.take_tape(), tape);
    // An offline Run's replay is offline: it asks nothing.
    let offline = run_to_end("generated", Some(Box::new(Replay::new(&[], true).unwrap())), OPEN);
    let without = run_to_end("generated", None, b"{}");
    assert_eq!(offline.digests().unwrap(), without.digests().unwrap());
    // A tape that is not one.
    assert!(Replay::new(&[b"{}".to_vec()], false).is_err());
}

/// A link's error stops the tick, with no tape entry of that call.
#[test]
fn a_links_error_stops_the_tick() {
    struct Failing;
    impl LlmLink for Failing {
        fn complete(&mut self, _task: &Task) -> Result<Reply> {
            Err(Error::Runtime("Claude budget_exceeded: stop".to_owned()))
        }
    }
    let mut run = run_of("generated");
    run.set_llm(Box::new(Failing), Limits::from_json(OPEN).unwrap()).unwrap();
    let stopped = run.advance(360).unwrap_err();
    assert_eq!(stopped.error.to_string(), "Claude budget_exceeded: stop");
    assert!(run.take_tape().is_empty());
}

/// A reply that is not one (a Python link's `complete` returning bytes that are not JSON) is the
/// link's error and stops the tick as any other, also where the rule that asked takes a
/// `ValueError` for a request turned down (`proposals::seek_after`, #666). The call keeps no tape
/// entry, so a Run that went on would be one its tape cannot answer again: the Run stops with the
/// request not counted as turned down, and its tape answers the ticks up to there again.
#[test]
fn a_reply_that_is_not_one_stops_the_tick() {
    /// Answers as `Fake`, except the tasks of `task`, whose reply is the bytes `not json`.
    struct Broken {
        fake: Fake,
        task: &'static str,
    }
    impl LlmLink for Broken {
        fn complete(&mut self, task: &Task) -> Result<Reply> {
            if task.task == self.task {
                return Reply::from_json(b"not json");
            }
            self.fake.complete(task)
        }
    }
    let rejected = |run: &PlainRun| {
        run.loaded.cell.with(|world| sheltersim_core::rules::kit::metrics_of(world).unwrap().get("support_request_rejected_count").copied()).unwrap()
    };
    for broken in [llm::SOCIAL_SUPPORT_REQUEST, llm::SUPPORT_PRIORITY] {
        let (fake, _) = Fake::new();
        let mut run = run_of("generated");
        run.set_llm(Box::new(Broken { fake, task: broken }), Limits::from_json(OPEN).unwrap()).unwrap();
        let stopped = match run.advance(240) {
            Err(stopped) => stopped,
            Ok(ran) => panic!("{broken}: the Run went on for {ran} minutes; support_request_rejected_count = {:?}", rejected(&run)),
        };
        assert_eq!(stopped.error, Error::Runtime("an LLM link's reply: not JSON".to_owned()), "{broken}");
        assert!(rejected(&run).is_none_or(|count| count == 0.0), "{broken}: {:?}", rejected(&run));
        // The tape answers the same ticks again, and is asked past its end where the Run stopped.
        let tape = run.take_tape();
        let mut replayed = run_of("generated");
        replayed.set_llm(Box::new(Replay::new(&tape, false).unwrap()), Limits::from_json(OPEN).unwrap()).unwrap();
        let again = replayed.advance(240).unwrap_err();
        assert_eq!((again.ran, again.minute, again.error.to_string()), (stopped.ran, stopped.minute, REPLAY_MISSING.to_owned()), "{broken}");
    }
}

/// In-memory files of a stored Run, without compression.
#[derive(Default)]
struct Files {
    journal: Vec<u8>,
    raw: Vec<Option<Vec<u8>>>,
    offset: u64,
}

impl Files {
    fn flush(&mut self, writer: &mut RunWriter) {
        while let Some(next) = writer.next() {
            let encoded = match next {
                Next::Line => {
                    self.raw.push(None);
                    writer.commit_line().unwrap()
                }
                Next::Piece { raw, .. } => {
                    let raw = raw.to_vec();
                    let length = raw.len() as u64;
                    self.raw.push(Some(raw));
                    let offset = self.offset;
                    self.offset += length;
                    writer.commit_piece(offset, length).unwrap()
                }
                Next::Copy { .. } => panic!("no copies here"),
            };
            self.journal.extend_from_slice(&encoded.bytes);
        }
    }

    fn piece(&self, chain: &Chain, position: usize) -> &[u8] {
        self.raw[chain.pieces()[position].index].as_deref().unwrap()
    }
}

/// A stored Run keeps the tape's entries in its `llm_tape` pieces, counted at each saved point. A
/// seek restores the saved point before the minute and computes the ticks after it from the tape's
/// entries after the point's count: the world is the Run's at that minute, and nothing is asked.
#[test]
fn a_stored_run_keeps_the_tape_and_a_seek_computes_from_it() {
    let export = serde_json::to_vec(&load::data("tick_core")).unwrap();
    let limits = Limits::from_json(OPEN).unwrap();
    let linked = |run: &mut PlainRun| {
        let (fake, _) = Fake::new();
        run.set_llm(Box::new(fake), limits).unwrap();
    };
    let mut run = PlainRun::of_worlds_json(&export, "generated").unwrap();
    linked(&mut run);
    let every = 120;
    let storing = Storing { model_versions: model_version::engine_signatures(), compression: "none".to_owned(), save_every: every };
    let mut writer = RunWriter::new();
    let mut files = Files::default();
    writer.start(&run, export.clone(), Some("generated".to_owned()), &storing).unwrap();
    files.flush(&mut writer);
    let schedule = Schedule { every };
    let duration = run.duration().unwrap();
    loop {
        let step = schedule.step(run.minute().unwrap(), 50, None);
        let ran = run.advance(step).unwrap();
        writer.take(&mut run, false).unwrap();
        if ran < step {
            break;
        }
        if schedule.due(run.minute().unwrap(), duration) {
            writer.save(&mut run).unwrap();
        }
        files.flush(&mut writer);
    }
    writer.take(&mut run, true).unwrap();
    writer.save(&mut run).unwrap();
    writer.finish(&mut run).unwrap();
    files.flush(&mut writer);
    let journal = Journal::parse(&files.journal).unwrap();
    let chain = Chain::new(journal.clone()).unwrap();
    let tape: Vec<Vec<u8>> =
        chain.records(RecordKind::Tape).unwrap().into_iter().flat_map(|position| records::read(files.piece(&chain, position)).unwrap()).collect();
    let end = journal.end().unwrap();
    assert!(end.counts.tape > 0);
    assert_eq!(end.counts.tape, tape.len() as u64);
    let points = journal.saved_points();
    assert!(points.len() >= 2);
    let counts: Vec<u64> = points.iter().map(|index| journal.saved(*index).unwrap().counts.tape).collect();
    assert!(counts.windows(2).all(|pair| pair[0] <= pair[1]) && counts[0] > 0, "{counts:?}");
    // A seek between two saved points (the core's, every reader's): the point restored, the ticks
    // after it from the tape, no link set.
    let minute = 300;
    let mut seeker = Seeker::new(&chain, minute, Replaying { offline: false, limits }).unwrap();
    let saved = *journal.saved(seeker.seek().from.unwrap()).unwrap();
    while let Some(position) = seeker.next(&chain).unwrap() {
        seeker.give(&chain, files.piece(&chain, position).to_vec()).unwrap();
    }
    let sought = seeker.finish().unwrap();
    assert!(sought.from < minute && sought.from == saved.minute);
    let mut seeking = sought.run;
    let from = saved.counts.tape as usize;
    let mut straight = PlainRun::of_worlds_json(&export, "generated").unwrap();
    linked(&mut straight);
    straight.advance(minute as u64).unwrap();
    assert_eq!(seeking.state_digest().unwrap(), straight.state_digest().unwrap());
    let calls = seeking.llm_calls() as usize;
    assert!(calls > 0);
    assert_eq!(seeking.take_tape(), tape[from..from + calls].to_vec());
}

/// `tick_core`'s worlds, as the bytes a stored Run starts from.
fn export() -> Vec<u8> {
    serde_json::to_vec(&load::data("tick_core")).unwrap()
}

/// The world `generated` computed to its end and stored with a saved point every `every` minutes,
/// without compression. `link` is called at minute 0 and at each saved point before the end,
/// before the ticks after it: where a host gives a Run its link. The Run at its end, and its files.
fn stored_run(every: u64, mut link: impl FnMut(i64, &mut PlainRun)) -> (PlainRun, Files) {
    let export = export();
    let mut run = PlainRun::of_worlds_json(&export, "generated").unwrap();
    let storing = Storing { model_versions: model_version::engine_signatures(), compression: "none".to_owned(), save_every: every };
    let mut writer = RunWriter::new();
    let mut files = Files::default();
    writer.start(&run, export, Some("generated".to_owned()), &storing).unwrap();
    files.flush(&mut writer);
    let schedule = Schedule { every };
    let duration = run.duration().unwrap();
    link(0, &mut run);
    loop {
        let step = schedule.step(run.minute().unwrap(), 50, None);
        let ran = run.advance(step).unwrap();
        writer.take(&mut run, false).unwrap();
        if ran < step {
            break;
        }
        let minute = run.minute().unwrap();
        if schedule.due(minute, duration) {
            writer.save(&mut run).unwrap();
            link(minute, &mut run);
        }
        files.flush(&mut writer);
    }
    writer.take(&mut run, true).unwrap();
    writer.save(&mut run).unwrap();
    writer.finish(&mut run).unwrap();
    files.flush(&mut writer);
    (run, files)
}

/// The world `generated` computed straight to `minute` without stopping, `link` called at the
/// minutes `stored_run` calls it at (0 and every `every` minutes).
fn straight_run(every: i64, minute: i64, mut link: impl FnMut(i64, &mut PlainRun)) -> PlainRun {
    let mut run = PlainRun::of_worlds_json(&export(), "generated").unwrap();
    let mut at = 0;
    while at < minute {
        link(at, &mut run);
        let next = (at + every).min(minute);
        assert_eq!(run.advance((next - at) as u64).unwrap(), (next - at) as u64);
        at = next;
    }
    run
}

/// The Run of the stored Run `journal` (its pieces in `files`) sought to `minute`, the host saying
/// `replaying`.
fn sought_run(journal: &[u8], files: &Files, minute: i64, replaying: Replaying) -> PlainRun {
    let chain = Chain::new(Journal::parse(journal).unwrap()).unwrap();
    let mut seeker = Seeker::new(&chain, minute, replaying).unwrap();
    while let Some(position) = seeker.next(&chain).unwrap() {
        seeker.give(&chain, files.piece(&chain, position).to_vec()).unwrap();
    }
    seeker.finish().unwrap().run
}

/// No one is asked about: every request is under the stress limit.
const NEVER: &[u8] =
    br#"{"social":{"stress_threshold":1.0,"cooldown_minutes":0,"global_per_day":1000,"per_agent_per_day":1000},"priority":{"stress_threshold":1.0,"global_per_day":1000}}"#;

/// A Run computed with a link that has asked nothing yet keeps no tape entry, but its rules have
/// counted what they did not ask (`support_priority_runtime_v1`). A seek between two saved points
/// links the Run again, and reaches the Run computed straight to that minute with the same link
/// (#628).
#[test]
fn a_seek_of_a_linked_run_without_tape_entries_is_the_run_computed_straight() {
    let limits = Limits::from_json(NEVER).unwrap();
    let linked = |_: i64, run: &mut PlainRun| {
        let (fake, _) = Fake::new();
        run.set_llm(Box::new(fake), limits).unwrap();
    };
    let every = 120;
    let (run, files) = stored_run(every, linked);
    // No call, no tape entry: only what was not asked, counted.
    assert_eq!(run.llm_calls(), 0);
    assert_eq!(Journal::parse(&files.journal).unwrap().end().unwrap().counts.tape, 0);
    let skipped = namespace(&run, "support_priority_runtime_v1").unwrap();
    assert!(skipped["skipped_by_reason"]["below_stress_threshold"].as_i64().unwrap() > 0, "{skipped}");
    let mut mismatches = Vec::new();
    for minute in [60_i64, 250, 301, 340] {
        let seeking = sought_run(&files.journal, &files, minute, Replaying { offline: false, limits });
        let straight = straight_run(every as i64, minute, linked);
        if seeking.state_digest().unwrap() != straight.state_digest().unwrap() {
            let state = |run: &PlainRun| namespace(run, "support_priority_runtime_v1");
            mismatches.push((minute, state(&seeking), state(&straight)));
        }
    }
    assert!(mismatches.is_empty(), "the seek differs from the straight Run (minute, sought, straight): {mismatches:?}");
}

/// A stored Run keeps how it was linked for each stretch of its ticks (its "llm_link" lines):
/// here without a link, then with one within the open limits, then with an offline one within
/// others. A seek into a stretch links the Run as it was there, whatever the host says, and
/// reaches the Run computed straight with the same links from the same minutes (#628, #629).
#[test]
fn a_stored_run_keeps_how_it_was_linked_and_a_seek_links_it_the_same_way() {
    let open = Linked { offline: false, limits: Limits::from_json(OPEN).unwrap() };
    let quiet = Linked { offline: true, limits: Limits::from_json(NEVER).unwrap() };
    let every = 120;
    let links = |minute: i64, run: &mut PlainRun| match minute {
        120 => {
            let (fake, _) = Fake::new();
            run.set_llm(Box::new(fake), open.limits).unwrap();
        }
        240 => run.set_llm(Box::new(Offline), quiet.limits).unwrap(),
        _ => {}
    };
    let (run, files) = stored_run(every, links);
    assert!(run.llm_calls() == 0 && run.linked() == Some(quiet));
    let journal = Journal::parse(&files.journal).unwrap();
    assert_eq!(journal.run().unwrap().format, FORMAT);
    assert!(journal.end().unwrap().counts.tape > 0);
    // A line where the link changes, before the pieces of the ticks computed with it: none for the
    // first stretch, one after each of the two saved points the link was given at.
    let lines: Vec<(usize, Option<Linked>)> = journal
        .entries()
        .iter()
        .enumerate()
        .filter_map(|(index, entry)| match entry.line {
            Line::Link(link) => Some((index, link)),
            _ => None,
        })
        .collect();
    let points = journal.saved_points();
    assert_eq!(lines, [(points[0] + 1, Some(open)), (points[1] + 1, Some(quiet))]);
    // How the Run was linked for the ticks after the exported world and after each saved point.
    let after = |index: usize| journal.link_after(index).unwrap();
    assert_eq!([after(journal.find("export").unwrap()), after(points[0]), after(points[1]), after(points[2])], [None, Some(open), Some(quiet), Some(quiet)]);
    for (minute, linked) in [(60, None), (120, Some(open)), (150, Some(open)), (239, Some(open)), (240, Some(quiet)), (300, Some(quiet)), (360, Some(quiet))] {
        let seeking = sought_run(&files.journal, &files, minute, Replaying::default());
        assert_eq!(seeking.linked(), linked, "minute {minute}");
        assert_eq!(seeking.state_digest().unwrap(), straight_run(every as i64, minute, links).state_digest().unwrap(), "minute {minute}");
    }
}

/// The files of a stored Run as the code before format v7 wrote them: the "run" line of format v6,
/// and no "llm_link" line (a line without a piece: the pieces are the same bytes at the same
/// places).
fn as_v6(files: &Files) -> Files {
    let mut v6 = Files { offset: files.offset, ..Files::default() };
    for (entry, raw) in Journal::parse(&files.journal).unwrap().entries().iter().zip(&files.raw) {
        let json = match entry.line {
            Line::Link(_) => continue,
            Line::Run(_) => entry.json.replace(FORMAT, FORMAT_V6),
            _ => entry.json.clone(),
        };
        v6.journal.extend_from_slice(format!("{json}\t{}\n", sheltersim_core::checkpoint::sha256_hex(json.as_bytes())).as_bytes());
        v6.raw.push(raw.clone());
    }
    v6
}

/// A stored Run of format v6 does not say how it was linked, and is read as it was before format
/// v7: a seek links it where it kept a tape, as the host says (within the model's limits where the
/// host says nothing), and going on with it writes no "llm_link" line.
#[test]
fn a_stored_run_of_format_v6_is_linked_where_it_kept_a_tape_as_the_host_says() {
    let limits = Limits::from_json(OPEN).unwrap();
    let linked = |_: i64, run: &mut PlainRun| {
        let (fake, _) = Fake::new();
        run.set_llm(Box::new(fake), limits).unwrap();
    };
    let every = 120;
    let (_, files) = stored_run(every, linked);
    assert!(Journal::parse(&files.journal).unwrap().entries().iter().any(|entry| matches!(entry.line, Line::Link(_))));
    let v6 = as_v6(&files);
    let journal = Journal::parse(&v6.journal).unwrap();
    assert_eq!((journal.run().unwrap().format, journal.run().unwrap().keeps_link()), (FORMAT_V6, false));
    assert!(journal.end().unwrap().counts.tape > 0);
    // The host says how the Run was linked: its tape answers within the limits the host gives.
    let seeking = sought_run(&v6.journal, &v6, 300, Replaying { offline: false, limits });
    assert_eq!(seeking.linked(), Some(Linked { offline: false, limits }));
    assert_eq!(seeking.state_digest().unwrap(), straight_run(every as i64, 300, linked).state_digest().unwrap());
    assert_eq!(sought_run(&v6.journal, &v6, 240, Replaying::default()).linked(), Some(Linked { offline: false, limits: Limits::default() }));
    // One that kept no tape is not linked, whatever the host says: format v6 cannot tell a linked
    // Run that has asked nothing from a Run without a link (#628 stays for it).
    let never = Limits::from_json(NEVER).unwrap();
    let (_, silent) = stored_run(every, |_, run| {
        let (fake, _) = Fake::new();
        run.set_llm(Box::new(fake), never).unwrap();
    });
    let silent = as_v6(&silent);
    assert_eq!(sought_run(&silent.journal, &silent, 300, Replaying { offline: false, limits: never }).linked(), None);
    // Going on with it from a saved point, linked: no "llm_link" line, in a journal of format v6.
    let head = journal.saved_points()[0];
    let mut run = sought_run(&v6.journal, &v6, journal.saved(head).unwrap().minute, Replaying { offline: false, limits });
    let mut writer = RunWriter::after(&journal, head).unwrap();
    assert_eq!(run.advance(60).unwrap(), 60);
    writer.save(&mut run).unwrap();
    let mut more = Files::default();
    more.flush(&mut writer);
    let gone_on = Journal::parse(&[&v6.journal[..journal.entries()[head].end as usize], &more.journal[..]].concat()).unwrap();
    assert_eq!(gone_on.saved_points().len(), 2);
    assert!(gone_on.entries().iter().all(|entry| !matches!(entry.line, Line::Link(_))));
    // The same going on with the Run of format v7 knows the link it had: no second line for it.
    let v7 = Journal::parse(&files.journal).unwrap();
    let head = v7.saved_points()[0];
    let mut run = sought_run(&files.journal, &files, v7.saved(head).unwrap().minute, Replaying::default());
    let mut writer = RunWriter::after(&v7, head).unwrap();
    assert_eq!(run.advance(60).unwrap(), 60);
    writer.save(&mut run).unwrap();
    let mut more = Files::default();
    more.flush(&mut writer);
    assert!(Journal::parse(&[&files.journal[..v7.entries()[head].end as usize], &more.journal[..]].concat()).unwrap().saved_points().len() == 2);
    assert!(!String::from_utf8_lossy(&more.journal).contains("llm_link"));
}
