//! The frame of a minute in the core (#264): `sheltersim_core::frame` on a Run (`plain::PlainRun`,
//! the browser's host) gives, byte for byte, the recorded frame of the same world at the same
//! minute, and the world's digest (`canonical::state_digest`) is that frame's `state_hash`. The
//! digests were recorded before #430; the frames, without the sections #500 removed, since then.
//! They pin the core's output now.
//!
//! The worlds and minutes are those of `data/frames.json`: the two worlds of `tick_core.json` (one
//! without a floor plan, whose people are at their zones' display points, and one whose facilities
//! an EffectProgram moves) and the world `arrivals` (people walking in on an approach route and
//! waiting at the door, open care requests, a log longer than the frame's scan of interactions).
//! Each is run from minute 0 in the core, and its frame read at each minute.

use std::fs;

use serde_json::Value;
use sheltersim_core::checkpoint::sha256_hex;
use sheltersim_core::frame::{Request, StateHash};
use sheltersim_core::plain::PlainRun;

fn read(name: &str) -> Vec<u8> {
    fs::read(format!("{}/tests/data/{name}.json", env!("CARGO_MANIFEST_DIR"))).unwrap()
}

/// What `frames.json` expects: each world, the file it is in, and its minutes with the frame's
/// sha256 and the world's digest there.
fn expected() -> Vec<(String, String, Vec<(i64, String, String)>)> {
    let fixture: Value = serde_json::from_slice(&read("frames")).unwrap();
    let mut worlds = Vec::new();
    for (name, frames) in fixture["expected"].as_object().unwrap() {
        let file = fixture["files"][name].as_str().unwrap().to_owned();
        let frames = frames
            .as_array()
            .unwrap()
            .iter()
            .map(|frame| (frame[0].as_i64().unwrap(), frame[1].as_str().unwrap().to_owned(), frame[2].as_str().unwrap().to_owned()))
            .collect();
        worlds.push((name.clone(), file, frames));
    }
    worlds
}

fn request(minute: i64, state_hash: StateHash<'_>) -> Request<'_> {
    Request { run_id: "run", branch_id: "main", computed_until: minute, state_hash }
}

/// The world run in the core to the minute.
fn run_to(run: &mut PlainRun, minute: i64) {
    while run.minute().unwrap() < minute {
        run.step().unwrap_or_else(|error| panic!("minute {}: {error:?}", run.minute().unwrap()));
    }
}

#[test]
fn the_core_s_frame_is_the_recorded_one_at_each_minute() {
    for (name, file, frames) in expected() {
        let mut run = PlainRun::of_worlds_json(&read(&file), &name).unwrap();
        for (minute, frame, state_hash) in frames {
            run_to(&mut run, minute);
            let made = run.frame(&request(minute, StateHash::Digest)).unwrap();
            assert_eq!(sha256_hex(&made), frame, "{name} at {minute}");
            assert_eq!(run.state_digest().unwrap(), state_hash, "{name} at {minute}");
        }
    }
}

#[test]
fn a_frame_names_the_digest_its_caller_holds_and_changes_nothing() {
    let mut run = PlainRun::of_worlds_json(&read("tick_core"), "generated").unwrap();
    run_to(&mut run, 40);
    let before = run.digests().unwrap();
    let digest = run.state_digest().unwrap();
    let given = "0".repeat(64);
    let made: Value = serde_json::from_slice(&run.frame(&request(40, StateHash::Given(&given))).unwrap()).unwrap();
    assert_eq!(made["state_hash"], given.as_str());
    assert_eq!(
        (&made["run_id"], &made["branch_id"], &made["minute"], &made["computed_until"]),
        (&Value::from("run"), &Value::from("main"), &Value::from(40), &Value::from(40))
    );
    let again: Value = serde_json::from_slice(&run.frame(&request(40, StateHash::Digest)).unwrap()).unwrap();
    assert_eq!(again["state_hash"], digest.as_str());
    // A frame of `replay-frames` (#500) has none.
    let omitted: Value = serde_json::from_slice(&run.frame(&request(40, StateHash::Omitted)).unwrap()).unwrap();
    assert_eq!(omitted["state_hash"], Value::Null);
    // Apart from the digest, the three frames are the same.
    let (mut first, mut second) = (made, again);
    first["state_hash"] = Value::Null;
    second["state_hash"] = Value::Null;
    assert_eq!(first, second);
    assert_eq!(second, omitted);
    // A frame is a read: the world is as it was, and its ticks go on as before.
    assert_eq!(run.digests().unwrap(), before);
    run_to(&mut run, 41);
}

/// The KPI history's rows of the Run's samples so far (`history::KpiTable`), as a stored Run's.
fn history_row(run: &PlainRun, minute: i64) -> Value {
    use sheltersim_core::history::{KpiQuery, KpiTable};
    let (packer, blocks) = run.host.samples.store();
    let mut tables = Vec::new();
    packer.write_tables(0, 0, &mut tables);
    let mut table = KpiTable::new();
    table.read_tables(&tables).unwrap();
    for block in blocks.blocks() {
        table.read_block(block).unwrap();
    }
    let query = KpiQuery { start: minute, end: minute, step: 1, limit: 1, after: None, filtered: false, run_id: "run", branch_id: "main" };
    let rows: Vec<Value> = serde_json::from_slice(&table.page(&query).unwrap().items).unwrap();
    rows.into_iter().next().unwrap()
}

#[test]
fn a_frame_s_recent_toilet_wait_is_the_history_s_of_the_tick_before() {
    // #448: the frame at a minute is of the world before that minute's tick, so its window of the
    // last 24 hours ends with the tick before, as the history's row of that minute does.
    // The world `arrivals`, run a little past its day.
    let mut entry = PlainRun::entry_of_worlds_json(&read("frames"), "arrivals").unwrap();
    entry["world"]["duration_minutes"] = Value::from(1800);
    let mut run = PlainRun::of_entry(&entry).unwrap();
    let mut differed = false;
    for minute in [30, 1440, 1441, 1500, 1700] {
        run_to(&mut run, minute);
        let frame: Value = serde_json::from_slice(&run.frame(&request(minute, StateHash::Omitted)).unwrap()).unwrap();
        let row = history_row(&run, minute - 1);
        let key = "toilet_wait_mean_24h_minutes";
        assert_eq!(frame["kpis"][key], row[key], "at {minute}");
        assert_eq!(frame["kpis"]["toilet_wait_count"], row["toilet_wait_count"], "at {minute}");
        differed |= frame["kpis"][key] != frame["kpis"]["toilet_wait_mean_minutes"];
    }
    // Past 24 hours the window leaves out the first day's waits.
    assert!(differed);
}

/// A frame of a minute is the same whether the Run computed its way to that minute or was restored
/// at a saved point of it (#623): the two worlds have the same digest, so their frames are the
/// same bytes. A person's `beliefs` in the frame are at most 16, and the two Runs hold the person's
/// beliefs in different orders: the computing Run in the order the person heard the claims, the
/// restored one in the saved document's (sorted by message ID). With more than 16 beliefs, heard
/// out of ID order, the frame shows the same 16 on both: the first by message ID.
#[test]
fn a_frame_s_beliefs_are_the_same_on_the_run_and_on_its_restored_saved_point() {
    use sheltersim_core::archive::Restore;
    use sheltersim_core::state::information::{BeliefRow, InformationRow, MessageRow, NAME};
    use sheltersim_core::world::WorldCell;
    use std::sync::Arc;

    let entry = PlainRun::entry_of_worlds_json(&read("tick_core"), "generated").unwrap();
    let mut run = PlainRun::of_entry(&entry).unwrap();
    run_to(&mut run, 30);
    // After the last tick's transaction, one person heard 20 claims, m-19 first and m-00 last: the
    // rules append each new belief to the person's map (`rules::information_events`), in the order
    // heard.
    run.loaded
        .cell
        .with(|world| {
            let (person, zone) = {
                let row = world.row::<InformationRow>(NAME).unwrap();
                let person = row.beliefs.keys().next().unwrap().clone();
                let zone = world.rows().unwrap().agents.get(&*person).unwrap().zone_id.clone();
                (person, zone)
            };
            let mut row = world.row_mut::<InformationRow>(NAME).unwrap();
            for index in (0..20).rev() {
                let id: Arc<str> = Arc::from(format!("m-{index:02}"));
                row.messages.insert(
                    id.clone(),
                    MessageRow {
                        id: id.clone(),
                        truth_status: Arc::from("unknown"),
                        source_id: Arc::from("rumor"),
                        zone_id: zone.clone(),
                        time: 29,
                        origin_event_id: Arc::from(format!("ev-{index:02}")),
                        origin_agent_id: person.clone(),
                    },
                );
                row.beliefs.get_mut(&*person).unwrap().insert(
                    id.clone(),
                    BeliefRow {
                        message_id: id.clone(),
                        belief: Arc::from("heard"),
                        source: Arc::from("rumor"),
                        last_contact: 29,
                        last_event_id: Arc::from(format!("ev-{index:02}")),
                        exposed: true,
                        belief_strength: 0.5,
                        share_propensity: 0.5,
                        correction_exposed: false,
                        correction_accepted: false,
                        ever_misbelieved: false,
                        ever_forgotten: false,
                        last_correction_accepted: false,
                    },
                );
            }
        })
        .unwrap();
    let computed = run.frame(&request(30, StateHash::Digest)).unwrap();

    // The same Run restored at its saved point of minute 30.
    run.seal_stores().unwrap();
    let point = run.saved_point().unwrap().to_bytes();
    let mut restore = Restore::new(&point).unwrap();
    let mut tables = Vec::new();
    run.loaded
        .cell
        .with(|world| {
            let log = world.log().unwrap();
            let (packer, blocks) = log.packed_store().unwrap();
            packer.write_tables(0, 0, &mut tables);
            restore.read_log_tables(&tables).unwrap();
            for block in blocks.blocks() {
                if restore.log_needed() {
                    restore.read_log_block(block).unwrap();
                }
            }
        })
        .unwrap();
    let (packer, blocks) = run.host.samples.store();
    let mut sample_tables = Vec::new();
    packer.write_tables(0, 0, &mut sample_tables);
    restore.read_sample_tables(&sample_tables).unwrap();
    for block in blocks.blocks() {
        if restore.samples_needed() {
            restore.read_sample_block(block).unwrap();
        }
    }
    let mut restored = PlainRun::restore(entry, restore).unwrap();
    assert_eq!(restored.state_digest().unwrap(), run.state_digest().unwrap());
    let again = restored.frame(&request(30, StateHash::Digest)).unwrap();

    let beliefs = |frame: &[u8]| -> Vec<Vec<String>> {
        let frame: Value = serde_json::from_slice(frame).unwrap();
        frame["people"]
            .as_array()
            .unwrap()
            .iter()
            .map(|person| person["beliefs"].as_object().unwrap().keys().cloned().collect())
            .filter(|keys: &Vec<String>| !keys.is_empty())
            .collect()
    };
    let first: Vec<String> = (0..16).map(|index| format!("m-{index:02}")).collect();
    assert_eq!(beliefs(&computed), [first], "the frame's beliefs on the computing Run");
    assert_eq!(beliefs(&computed), beliefs(&again), "the frame's beliefs: computing Run (left), restored Run (right)");
    assert_eq!(sha256_hex(&computed), sha256_hex(&again));
}
