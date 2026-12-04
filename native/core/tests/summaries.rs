//! The summary of a world for the intervention's reading in the core (#302):
//! `sheltersim_core::summary` on a Run (`plain::PlainRun`, the browser's host) gives, byte for
//! byte, the recorded canonical JSON of the summary of the same world at the same minute.
//!
//! The worlds, the minutes and the summaries are `tests/data/summaries.json`: the two worlds of
//! `tick_core.json`, a world with a staff member away, a pending shipment and people who come, go
//! and step out (`operations`), and a world of one zone (`one_zone`). Each is run from minute 0 in
//! the core, and its summary read at each minute. The summaries were recorded before #430 and pin
//! the core's output now.
//!
//! A world whose stalls went out while people used them (#631, #632) is
//! `fixtures/scenarios/failure_day3.json` with its outages moved: the summary and the reading of
//! a text are given at those minutes too.

use std::fs;

use serde_json::Value;
use sheltersim_core::answers::interventions::PreviewPlan;
use sheltersim_core::answers::records::RunFiles;
use sheltersim_core::checkpoint::sha256_hex;
use sheltersim_core::plain::PlainRun;

fn read(name: &str) -> Vec<u8> {
    fs::read(format!("{}/tests/data/{name}.json", env!("CARGO_MANIFEST_DIR"))).unwrap()
}

/// The world run in the core to the minute.
fn run_to(run: &mut PlainRun, minute: i64) {
    while run.minute().unwrap() < minute {
        run.step().unwrap_or_else(|error| panic!("minute {}: {error:?}", run.minute().unwrap()));
    }
}

#[test]
fn the_core_s_summary_is_the_recorded_one_at_each_minute() {
    let fixture: Value = serde_json::from_slice(&read("summaries")).unwrap();
    for (name, summaries) in fixture["expected"].as_object().unwrap() {
        let file = fixture["files"][name].as_str().unwrap();
        let mut run = PlainRun::of_worlds_json(&read(file), name).unwrap();
        for item in summaries.as_array().unwrap() {
            let minute = item[0].as_i64().unwrap();
            run_to(&mut run, minute);
            let made = run.scenario_summary().unwrap();
            if name == fixture["full"]["world"].as_str().unwrap() && minute == fixture["full"]["minute"].as_i64().unwrap() {
                let made: Value = serde_json::from_slice(&made).unwrap();
                assert_eq!(made, fixture["full"]["summary"], "{name} at {minute}");
            }
            assert_eq!(sha256_hex(&made), item[1].as_str().unwrap(), "{name} at {minute}");
        }
    }
}

#[test]
fn a_summary_changes_nothing() {
    let mut run = PlainRun::of_worlds_json(&read("summaries"), "operations").unwrap();
    run_to(&mut run, 12);
    let before = run.digests().unwrap();
    let first = run.scenario_summary().unwrap();
    assert_eq!(run.scenario_summary().unwrap(), first);
    assert_eq!(run.digests().unwrap(), before);
}

/// The minute the four toilets of `stalls_out_in_use` go out.
const OUT: i64 = 10;

/// `fixtures/scenarios/failure_day3.json` (100 people, four toilets of one stall) with a
/// `facility_outage` of each toilet's stall at minute `OUT`, when each is in use: the Run at
/// minute 0. The people in the stalls finish their use (#188), so from minute 11 to 15 a toilet
/// has no working unit and one person in it.
fn stalls_out_in_use() -> PlainRun {
    let path = format!("{}/../../fixtures/scenarios/failure_day3.json", env!("CARGO_MANIFEST_DIR"));
    let mut scenario: Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
    let template = scenario["scheduled_events"][0].clone();
    assert_eq!(template["event_type"], "facility_outage");
    let events: Vec<Value> = (1..=4)
        .map(|index| {
            let mut event = template.clone();
            event["id"] = Value::from(format!("toilet{index}-outage"));
            event["due_minute"] = Value::from(OUT);
            event["sequence"] = Value::from(index - 1);
            event["payload"]["facility_id"] = Value::from(format!("toilet_{index}"));
            event
        })
        .collect();
    scenario["scheduled_events"] = Value::from(events);
    let entry = sheltersim_core::initial::entry(&serde_json::to_vec(&scenario).unwrap()).unwrap();
    PlainRun::of_json(&entry).unwrap()
}

/// The toilets of a summary as `(id, working_units, active_occupancy)`.
fn toilets(summary: &[u8]) -> Vec<(String, i64, i64)> {
    let summary: Value = serde_json::from_slice(summary).unwrap();
    let facilities = summary["facilities"].as_array().unwrap();
    let toilets = facilities.iter().filter(|facility| facility["kind"] == "toilet");
    toilets
        .map(|facility| {
            (facility["id"].as_str().unwrap().to_owned(), facility["working_units"].as_i64().unwrap(), facility["active_occupancy"].as_i64().unwrap())
        })
        .collect()
}

/// An outage takes a facility's units while people use them, and they finish their use (#188):
/// the summary of the world at those minutes is given, with the units that work and the people
/// still in the facility as they are.
#[test]
fn a_summary_is_given_while_people_finish_their_use_of_units_that_went_out() {
    let mut run = stalls_out_in_use();
    let mut over = Vec::new();
    for minute in OUT..=OUT + 10 {
        run_to(&mut run, minute);
        let summary = run.scenario_summary().unwrap_or_else(|error| panic!("minute {minute}: {error:?}"));
        let toilets = toilets(&summary);
        assert_eq!(toilets.len(), 4, "minute {minute}");
        if minute > OUT {
            assert!(toilets.iter().all(|(_, working, _)| *working == 0), "minute {minute}: {toilets:?}");
        }
        over.push(toilets.iter().filter(|(_, working, occupancy)| occupancy > working).count());
    }
    // At the minute of the outage every stall works and is in use; a minute later none works and
    // each still holds its user; then they leave one by one.
    assert_eq!(over, [0, 4, 3, 2, 1, 1, 0, 0, 0, 0, 0]);
}

/// The preview of an intervention's text (`PreviewPlan`, offline) at a minute when people still
/// finish their use of units that went out: the text is read as at any other minute, and as the
/// same program, typed, is checked at that minute.
#[test]
fn a_text_s_preview_is_given_while_people_finish_their_use_of_units_that_went_out() {
    let files = RunFiles {
        run: Some(br#"{"schema_version":1}"#.to_vec()),
        branches: vec![("main".to_owned(), br#"{"schema_version":1,"branch_id":"main","checkpoint_hash":"h","fork_minute":0,"computed_until":20}"#.to_vec())],
    };
    let id = "0123456789abcdef0123456789abcdef";
    let preview = |minute: i64, asked: Value| {
        let mut body = serde_json::json!({"minute": minute});
        body.as_object_mut().unwrap().extend(asked.as_object().unwrap().clone());
        let plan = PreviewPlan::new(Some(&serde_json::to_vec(&body).unwrap()), "p", "r", &files, "main").unwrap();
        let mut run = stalls_out_in_use();
        run_to(&mut run, minute);
        let (answer, draft) = plan.answer(&mut run, id).unwrap_or_else(|error| panic!("minute {minute}, {asked}: {error:?}"));
        assert!(draft.is_some(), "minute {minute}, {asked}");
        serde_json::from_slice::<Value>(&answer).unwrap()
    };
    let text = serde_json::json!({"text": "スタッフを3人追加"});
    // After the last of them left (minute 16), and while they are still in the stalls.
    let after = preview(OUT + 6, text.clone());
    let during = preview(OUT + 1, text);
    assert_eq!(during["status"], after["status"]);
    let effect = &during["program"]["effects"][0];
    assert_eq!((&effect["op"], &effect["parameters"]["count"], &effect["start_minute"]), (&Value::from("add_staff"), &Value::from(3), &Value::from(OUT + 1)));
    // The same effects but for the minute they start at.
    let mut later = during["program"]["effects"].clone();
    later[0]["start_minute"] = Value::from(OUT + 6);
    assert_eq!(later, after["program"]["effects"]);
    // The program the text gave, typed, is checked on the same world.
    let typed = preview(OUT + 1, serde_json::json!({"program": during["program"]}));
    assert_eq!(typed["program"]["effects"], during["program"]["effects"]);
}
