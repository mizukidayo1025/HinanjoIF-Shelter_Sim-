//! What a Run in the browser stores (`archive`, #252 PR 6-5): the sealed blocks of its packed log
//! and samples, taken as a Run goes, with the tables' new entries before them, and its last world
//! without the log; read back in that order, they give the Run's digests. Bytes that are not such
//! pieces are an error.
//!
//! Saved points (#251): the Run at a minute, restored from its saved point and the stored log's and
//! samples' first records and samples, has the Run's digests at that minute and goes on to the
//! Run's end with the same digests.

use crate::support;

use std::collections::HashMap;
use std::sync::Arc;

use sheltersim_core::archive::{world_part_digests, world_parts, LogReader, Restore, SampleReader, SavedPoint, SAVED_POINT_VERSION};
use sheltersim_core::canonical::{state_digest, TREE_CHUNK_ITEMS};
use sheltersim_core::checkpoint::sha256_hex;
use sheltersim_core::events::log::EventLog;
use sheltersim_core::events::packed::{Blocks, Packer, Unpacked};
use sheltersim_core::frame::{Request, StateHash};
use sheltersim_core::plain::PlainRun;
use sheltersim_core::world::WorldCell;
use support::load;

/// The pieces stored so far, in order, and how much of each store they cover.
#[derive(Default)]
struct Stored {
    pieces: Vec<(&'static str, Vec<u8>)>,
    log: (usize, usize, usize),
    samples: (usize, usize, usize),
}

/// The new table entries and the newly sealed blocks (every block when `last`) of a store.
fn take(
    kind: (&'static str, &'static str),
    packer: &Packer,
    blocks: &Blocks,
    at: &mut (usize, usize, usize),
    last: bool,
    pieces: &mut Vec<(&'static str, Vec<u8>)>,
) {
    let (strings, shapes, written) = *at;
    let end = if last { blocks.blocks().len() } else { blocks.sealed() };
    if end > written {
        let mut tables = Vec::new();
        packer.write_tables(strings, shapes, &mut tables);
        pieces.push((kind.0, tables));
        for block in &blocks.blocks()[written..end] {
            pieces.push((kind.1, block.clone()));
        }
        *at = (packer.strings().len(), packer.shapes().len(), end);
    }
}

fn flush(run: &PlainRun, stored: &mut Stored, last: bool) {
    run.loaded
        .cell
        .with(|world| {
            let log = world.log().unwrap();
            let (packer, blocks) = log.packed_store().unwrap();
            take(("log_tables", "log_block"), packer, blocks, &mut stored.log, last, &mut stored.pieces);
        })
        .unwrap();
    let (packer, blocks) = run.host.samples.store();
    take(("sample_tables", "sample_block"), packer, blocks, &mut stored.samples, last, &mut stored.pieces);
}

fn read_back(pieces: &[(&'static str, Vec<u8>)]) -> (LogReader, SampleReader) {
    let mut log = LogReader::new();
    let mut samples = SampleReader::new();
    for (kind, bytes) in pieces {
        match *kind {
            "log_tables" => log.read_tables(bytes).unwrap(),
            "log_block" => drop(log.read_block(bytes).unwrap()),
            "sample_tables" => samples.read_tables(bytes).unwrap(),
            "sample_block" => drop(samples.read_block(bytes).unwrap()),
            other => panic!("{other}"),
        }
    }
    (log, samples)
}

/// Each world of `tick_core.json`, stored every 60 ticks and at the end: read back, its log, its
/// samples and its last world give the Run's digests.
#[test]
fn a_stored_run_reads_back_to_the_run_s_digests() {
    for name in ["small_replay", "generated"] {
        let fixture = load::entry("tick_core", name);
        let ticks = fixture["expected"]["ticks"].as_i64().unwrap();
        let mut run = PlainRun::of_entry(&fixture).unwrap();
        let mut stored = Stored::default();
        for at in 0..ticks {
            run.step().unwrap();
            if at % 60 == 59 {
                flush(&run, &mut stored, false);
            }
        }
        flush(&run, &mut stored, true);
        let digests: HashMap<&str, String> = run.digests().unwrap().into_iter().collect();
        let (log, samples) = read_back(&stored.pieces);
        let count = run.loaded.cell.with(|world| world.log().unwrap().len()).unwrap();
        assert!(run.loaded.cell.with(|world| world.log().unwrap().all_packed()).unwrap(), "{name}");
        assert_eq!(log.records(), count as u64, "{name}");
        assert_eq!(log.digest(), digests["event_log"], "{name}");
        assert_eq!(samples.samples(), run.host.samples.len() as u64, "{name}");
        assert_eq!(samples.digest(), run.host.metrics_digest(), "{name}");
        assert_eq!(samples.digest(), fixture["expected"]["metrics"].as_str().unwrap(), "{name}");
        let world = run.loaded.cell.with(|world| world_parts(world).unwrap()).unwrap();
        let parts = world_part_digests(&world).unwrap();
        assert_eq!(parts.len(), digests.len() - 1, "{name}");
        for (part, digest) in &parts {
            assert_eq!(&digests[part.as_str()], digest, "{name}: {part}");
        }
        // A world piece cut short, or with bytes after it, is not one.
        assert!(world_part_digests(&world[..world.len() - 1]).is_err());
        let mut longer = world.clone();
        longer.push(0);
        assert!(world_part_digests(&longer).is_err());
    }
}

/// A log of several blocks, stored as they seal while records are appended and rolled back: read
/// back, the digest of what the log holds at the end.
#[test]
fn sealed_blocks_stored_as_records_go_read_back_to_the_log() {
    let fixture = load::entry("tick_core", "generated");
    let mut run = PlainRun::of_entry(&fixture).unwrap();
    for _ in 0..fixture["expected"]["ticks"].as_i64().unwrap() {
        run.step().unwrap();
    }
    let records: Vec<Unpacked> = run
        .loaded
        .cell
        .with(|world| {
            let log = world.log().unwrap();
            (0..log.len()).map(|index| log.record(index).unwrap().unwrap()).collect()
        })
        .unwrap();
    let mut log = EventLog::new();
    log.pack_records().unwrap();
    let mut pieces = Vec::new();
    let mut at = (0, 0, 0);
    let mut sealed_while_going = 0;
    for copy in 0..40 {
        // Each copy appended in a transaction, the last ten of it rolled back and appended again.
        for (index, record) in records.iter().enumerate() {
            let mut again = record.clone();
            again.event.event_id = Arc::from(format!("{}.{copy}", record.event.event_id));
            again.event.sequence += copy * 1_000_000;
            if index == records.len() - 10 {
                let mark = log.mark();
                for later in &records[index..] {
                    let mut taken = later.clone();
                    taken.event.event_id = Arc::from(format!("{}.{copy}.taken", later.event.event_id));
                    taken.event.sequence += copy * 1_000_000 + 500_000;
                    log.append_row(&taken.event, taken.realized_minute, taken.status, taken.detail.as_deref()).unwrap();
                }
                log.rollback(mark);
            }
            log.append_row(&again.event, again.realized_minute, again.status, again.detail.as_deref()).unwrap();
        }
        let (packer, blocks) = log.packed_store().unwrap();
        let before = at.2;
        take(("log_tables", "log_block"), packer, blocks, &mut at, false, &mut pieces);
        sealed_while_going += at.2 - before;
    }
    let (packer, blocks) = log.packed_store().unwrap();
    take(("log_tables", "log_block"), packer, blocks, &mut at, true, &mut pieces);
    assert!(sealed_while_going >= 2, "{sealed_while_going} blocks sealed as records went");
    let (reader, _) = read_back(&pieces);
    let mut json = vec![b'['];
    for index in 0..log.len() {
        if index > 0 {
            json.push(b',');
        }
        assert!(log.write_record(index, &mut json).unwrap());
    }
    json.push(b']');
    assert_eq!(reader.records(), log.len() as u64);
    assert_eq!(reader.digest(), sha256_hex(&json));
}

/// Tables that skip entries or repeat them, blocks read before their tables, and bytes cut short
/// are errors; a reader that refused a table is as it was.
#[test]
fn pieces_out_of_order_or_changed_are_errors() {
    let fixture = load::entry("tick_core", "small_replay");
    let mut run = PlainRun::of_entry(&fixture).unwrap();
    for _ in 0..120 {
        run.step().unwrap();
    }
    let mut stored = Stored::default();
    flush(&run, &mut stored, true);
    let tables = &stored.pieces.iter().find(|(kind, _)| *kind == "log_tables").unwrap().1;
    let block = &stored.pieces.iter().find(|(kind, _)| *kind == "log_block").unwrap().1;
    // A block before its tables names strings no table holds.
    assert!(LogReader::new().read_block(block).is_err());
    let mut reader = LogReader::new();
    reader.read_tables(tables).unwrap();
    // The same entries again: they do not follow the table's.
    assert!(reader.read_tables(tables).is_err());
    assert_eq!(reader.read_block(block).unwrap() as u64, reader.records());
    for end in [0, 1, tables.len() / 2, tables.len() - 1] {
        assert!(LogReader::new().read_tables(&tables[..end]).is_err(), "cut at {end}");
    }
    let mut longer = tables.clone();
    longer.push(0);
    assert!(LogReader::new().read_tables(&longer).is_err());
    // Entries that start past the table's end leave a gap.
    let (packer, _) =
        run.loaded.cell.with(|world| world.log().unwrap().packed_store().map(|(packer, blocks)| (packer.clone(), blocks.clone())).unwrap()).unwrap();
    let mut gap = Vec::new();
    packer.write_tables(1, 0, &mut gap);
    assert!(LogReader::new().read_tables(&gap).is_err());
    for end in 0..block.len().min(200) {
        let mut cut = LogReader::new();
        cut.read_tables(tables).unwrap();
        let _ = cut.read_block(&block[..end]);
    }
    let samples = &stored.pieces.iter().find(|(kind, _)| *kind == "sample_block").unwrap().1;
    assert!(SampleReader::new().read_block(samples).is_err());
}

/// The Run's digests now: each part's and the samples'.
fn digests_of(run: &PlainRun) -> (Vec<(&'static str, String)>, String) {
    (run.digests().unwrap(), run.host.metrics_digest())
}

/// The Run at a saved point: the saved point, then the stored pieces in order until it has the
/// records and samples it needs.
fn restored(fixture: &serde_json::Value, point: &[u8], pieces: &[(&'static str, Vec<u8>)]) -> sheltersim_core::error::Result<PlainRun> {
    let mut restore = Restore::new(point)?;
    for (kind, bytes) in pieces {
        if !restore.log_needed() && !restore.samples_needed() {
            break;
        }
        match *kind {
            "log_tables" => restore.read_log_tables(bytes)?,
            "log_block" => drop(restore.read_log_block(bytes)?),
            "sample_tables" => restore.read_sample_tables(bytes)?,
            "sample_block" => drop(restore.read_sample_block(bytes)?),
            other => panic!("{other}"),
        }
    }
    PlainRun::restore(fixture.clone(), restore)
}

/// A Run of each world of `tick_core.json` saved every `every` minutes as it goes (`small_replay`
/// is one day, saved every 6 hours): restored at each saved point, the Run has the digests the Run
/// had at that minute and saves the same point again; restored at a minute in the middle, it goes
/// on to the end with the Run's digests.
#[test]
fn a_run_restored_at_a_saved_point_goes_on_as_the_run_did() {
    for (name, every) in [("small_replay", 360), ("generated", 60)] {
        let fixture = load::entry("tick_core", name);
        let ticks = fixture["expected"]["ticks"].as_i64().unwrap();
        let mut run = PlainRun::of_entry(&fixture).unwrap();
        let mut stored = Stored::default();
        let mut points = Vec::new();
        for at in 1..=ticks {
            run.step().unwrap();
            if at % 60 == 0 {
                flush(&run, &mut stored, false);
            }
            if at % every == 0 {
                points.push((at, run.saved_point().unwrap().to_bytes(), digests_of(&run)));
            }
        }
        flush(&run, &mut stored, true);
        let end = digests_of(&run);
        assert!(points.len() >= 4, "{name}: {} saved points", points.len());
        for (minute, point, digests) in &points {
            let again = restored(&fixture, point, &stored.pieces).unwrap();
            assert_eq!(again.minute().unwrap(), *minute, "{name}");
            assert_eq!(&digests_of(&again), digests, "{name} at {minute}");
            assert_eq!(&again.saved_point().unwrap().to_bytes(), point, "{name} at {minute}");
        }
        let (minute, point, _) = &points[points.len() / 2 - 1];
        let mut again = restored(&fixture, point, &stored.pieces).unwrap();
        for _ in *minute..ticks {
            again.step().unwrap();
        }
        assert_eq!(digests_of(&again), end, "{name} from {minute}");
        assert_eq!(again.host.metrics_digest(), fixture["expected"]["metrics"].as_str().unwrap(), "{name}");
    }
}

/// A Run that seals its blocks at each saved point and stores them before it (#267): every saved
/// point is restored from the pieces stored before it alone. Restored there, the Run stores its
/// own pieces after them, as the Run went on: the store then reads back to the end digests of the
/// Run that never stopped, and so does a store that goes on from several points in turn. Sealing
/// changes no digest.
#[test]
fn a_run_sealed_at_its_saved_points_goes_on_storing_after_a_restore() {
    for (name, every) in [("small_replay", 360), ("generated", 60)] {
        let fixture = load::entry("tick_core", name);
        let ticks = fixture["expected"]["ticks"].as_i64().unwrap();
        let mut plain = PlainRun::of_entry(&fixture).unwrap();
        for _ in 0..ticks {
            plain.step().unwrap();
        }
        let end = digests_of(&plain);
        // The Run sealed and saved every `every` minutes, its pieces stored every 25 ticks.
        let mut run = PlainRun::of_entry(&fixture).unwrap();
        let mut stored = Stored::default();
        let mut points = Vec::new();
        for at in 1..=ticks {
            run.step().unwrap();
            if at % 25 == 0 {
                flush(&run, &mut stored, false);
            }
            if at % every == 0 && at < ticks {
                run.seal_stores().unwrap();
                flush(&run, &mut stored, false);
                points.push((at, run.saved_point().unwrap().to_bytes(), stored.pieces.len(), stored.log, stored.samples, digests_of(&run)));
            }
        }
        flush(&run, &mut stored, true);
        assert_eq!(digests_of(&run), end, "{name}: sealing changed a digest");
        assert!(points.len() >= 3, "{name}: {} saved points", points.len());
        // Each point from the pieces stored before it, then on to the end storing after them.
        for (minute, point, pieces, log, samples, digests) in &points {
            let mut again = restored(&fixture, point, &stored.pieces[..*pieces]).unwrap();
            assert_eq!(&digests_of(&again), digests, "{name} at {minute}");
            let mut going = Stored { pieces: stored.pieces[..*pieces].to_vec(), log: *log, samples: *samples };
            for at in *minute + 1..=ticks {
                again.step().unwrap();
                if at % 25 == 0 {
                    flush(&again, &mut going, false);
                }
            }
            flush(&again, &mut going, true);
            assert_eq!(digests_of(&again), end, "{name} from {minute}");
            let (log_back, samples_back) = read_back(&going.pieces);
            assert_eq!(log_back.digest(), end.0.iter().find(|(part, _)| *part == "event_log").unwrap().1, "{name} from {minute}: the stored log");
            assert_eq!(samples_back.digest(), end.1, "{name} from {minute}: the stored samples");
        }
        // Stopped and restored at every point in turn, each time from what the last one stored.
        let mut going = Stored::default();
        let mut again = PlainRun::of_entry(&fixture).unwrap();
        for at in 1..=ticks {
            again.step().unwrap();
            if at % every == 0 && at < ticks {
                again.seal_stores().unwrap();
                flush(&again, &mut going, false);
                let point = again.saved_point().unwrap().to_bytes();
                again = restored(&fixture, &point, &going.pieces).unwrap();
            }
        }
        flush(&again, &mut going, true);
        assert_eq!(digests_of(&again), end, "{name}: restored at every point");
        let (log_back, samples_back) = read_back(&going.pieces);
        assert_eq!(log_back.records(), again.loaded.cell.with(|world| world.log().unwrap().len()).unwrap() as u64, "{name}");
        assert_eq!(samples_back.digest(), end.1, "{name}: restored at every point, the stored samples");
    }
}

/// The world's digest without the log's node a Run keeps (#266): every record read again.
fn uncached_digest(run: &PlainRun) -> String {
    run.loaded.cell.with(|world| state_digest(world, &run.rng_state)).unwrap().unwrap()
}

/// A Run keeps its log's node between digests (#266) and reads only the records added since: its
/// digest is the uncached one after each tick, across the log's runs of `TREE_CHUNK_ITEMS`
/// records, and in a Run restored at a saved point, whose first digest builds the node.
#[test]
fn a_run_s_kept_digest_of_its_log_is_the_digest_read_again() {
    for (name, every) in [("small_replay", 360), ("generated", 60)] {
        let fixture = load::entry("tick_core", name);
        let ticks = fixture["expected"]["ticks"].as_i64().unwrap();
        let mut run = PlainRun::of_entry(&fixture).unwrap();
        let mut stored = Stored::default();
        let mut points = Vec::new();
        let records = |run: &PlainRun| run.loaded.cell.with(|world| world.log().unwrap().len()).unwrap();
        let mut runs_crossed = 0;
        let mut last = records(&run);
        assert_eq!(run.state_digest().unwrap(), uncached_digest(&run), "{name} at 0");
        for at in 1..=ticks {
            run.step().unwrap();
            // The kept digest after every tick; the uncached one (slow) every 10 ticks and where
            // the log closed a run of records the node held open.
            let kept = run.state_digest().unwrap();
            let now = records(&run);
            let crossed = now / TREE_CHUNK_ITEMS > last / TREE_CHUNK_ITEMS && last % TREE_CHUNK_ITEMS != 0;
            if crossed || at % 10 == 0 {
                assert_eq!(kept, uncached_digest(&run), "{name} at {at}");
            }
            runs_crossed += usize::from(crossed);
            last = now;
            if at % 60 == 0 {
                flush(&run, &mut stored, false);
            }
            if at % every == 0 {
                points.push((at, run.saved_point().unwrap().to_bytes()));
            }
        }
        flush(&run, &mut stored, true);
        assert!(runs_crossed >= 2, "{name}: the log crossed {runs_crossed} runs of records with one open");
        let (minute, point) = &points[points.len() / 2 - 1];
        let mut again = restored(&fixture, point, &stored.pieces).unwrap();
        assert_eq!(again.state_digest().unwrap(), uncached_digest(&again), "{name} restored at {minute}");
        for at in *minute + 1..(*minute + 30).min(ticks) {
            again.step().unwrap();
            let frame: serde_json::Value =
                serde_json::from_slice(&again.frame(&Request { run_id: "run", branch_id: "main", computed_until: at, state_hash: StateHash::Digest }).unwrap())
                    .unwrap();
            assert_eq!(frame["state_hash"], uncached_digest(&again).as_str(), "{name} restored, at {at}");
        }
    }
}

/// A saved point of another version, cut short or changed, and a store that ends before the saved
/// point's records or samples, are errors, never a panic.
#[test]
fn saved_points_that_are_not_ones_are_errors() {
    let fixture = load::entry("tick_core", "small_replay");
    let mut run = PlainRun::of_entry(&fixture).unwrap();
    for _ in 0..120 {
        run.step().unwrap();
    }
    let mut stored = Stored::default();
    flush(&run, &mut stored, true);
    let point = run.saved_point().unwrap();
    let bytes = point.to_bytes();
    assert_eq!(SavedPoint::of_bytes(&bytes).unwrap(), point);
    let mut other = bytes.clone();
    other[4] = (SAVED_POINT_VERSION + 1) as u8;
    let error = SavedPoint::of_bytes(&other).unwrap_err().to_string();
    assert!(error.contains("version"), "{error}");
    other[4] = 0;
    assert!(SavedPoint::of_bytes(&other).is_err());
    for end in [0, 3, 4, 5, 8, bytes.len() / 2, bytes.len() - 1] {
        assert!(restored(&fixture, &bytes[..end], &stored.pieces).is_err(), "cut at {end}");
    }
    let mut longer = bytes.clone();
    longer.push(0);
    assert!(restored(&fixture, &longer, &stored.pieces).is_err());
    for at in (0..bytes.len()).step_by(bytes.len() / 97 + 1) {
        let mut changed = bytes.clone();
        changed[at] ^= 0x5a;
        let _ = restored(&fixture, &changed, &stored.pieces);
    }
    // Only the samples, or only the log: the store ends before the saved point's.
    let samples: Vec<_> = stored.pieces.iter().filter(|(kind, _)| kind.starts_with("sample")).cloned().collect();
    assert!(restored(&fixture, &bytes, &samples).is_err());
    let log: Vec<_> = stored.pieces.iter().filter(|(kind, _)| kind.starts_with("log")).cloned().collect();
    assert!(restored(&fixture, &bytes, &log).is_err());
    // A saved point whose world is of another minute than its own.
    let mut moved = point.clone();
    moved.minute += 1;
    assert!(restored(&fixture, &moved.to_bytes(), &stored.pieces).is_err());
    assert!(restored(&fixture, &bytes, &stored.pieces).is_ok());
}

/// The return walks of the people of `run`'s log from `from` on (minute, agent, route edges, status).
fn returns_after(run: &PlainRun, from: i64) -> Vec<(i64, String, String, String)> {
    let [blocks, _] = run.log_block_counts().unwrap();
    (0..blocks)
        .flat_map(|block| run.log_block_json(block).unwrap())
        .map(|raw| serde_json::from_slice::<serde_json::Value>(&raw).unwrap())
        .filter(|record| record["event"]["due_minute"].as_i64().unwrap() >= from)
        .filter(|record| record["event"]["event_type"] == "agent_travel_complete" && record["event"]["payload"]["purpose"] == "return")
        .map(|record| {
            let event = &record["event"];
            (
                event["due_minute"].as_i64().unwrap(),
                event["payload"]["agent_id"].as_str().unwrap().to_owned(),
                event["payload"]["route_edge_ids"].to_string(),
                record["status"].to_string(),
            )
        })
        .collect()
}

/// A Run restored before the dispatch in which a geometry event closes a route goes on as the Run
/// that never stopped, also where an event later in that dispatch walks someone home along the
/// route (#664): `route_closed` with its closing moved to minute 7 and onto the sleeping area's way
/// in (`route_corridor_sleeping`), the minute A003's toilet service completes and A003 walks home
/// along it. The Run that never stopped holds the people's router of an earlier tick; one restored
/// at minute 7, or at minute 6 (nobody walks in that tick), holds none when the dispatch begins.
#[test]
fn a_run_restored_before_a_route_closes_walks_people_home_as_the_run_did() {
    let mut fixture = load::entry("tick_core", "route_closed");
    const CLOSING: i64 = 7;
    for event in fixture["world"]["event_queue"].as_array_mut().unwrap() {
        event["payload"]["target_id"] = serde_json::json!("route_corridor_sleeping");
        if event["event_id"] == "effect-event-0" {
            event["due_minute"] = serde_json::json!(CLOSING);
        }
    }
    let ticks = fixture["expected"]["ticks"].as_i64().unwrap();
    let mut run = PlainRun::of_entry(&fixture).unwrap();
    let mut stored = Stored::default();
    let mut points = Vec::new();
    for at in 1..=ticks {
        run.step().unwrap();
        if at % 60 == 0 {
            flush(&run, &mut stored, false);
        }
        if at == CLOSING - 1 || at == CLOSING {
            points.push((at, run.saved_point().unwrap().to_bytes()));
        }
    }
    flush(&run, &mut stored, true);
    let end = digests_of(&run);
    let kept = returns_after(&run, CLOSING);
    // The walk home the closing's dispatch planned: along the route, as the router of before it says.
    assert_eq!(kept.first().map(|walk| (walk.0, walk.1.as_str())), Some((CLOSING + 2, "A003")), "{kept:?}");
    for (minute, point) in &points {
        let mut again = restored(&fixture, point, &stored.pieces).unwrap();
        assert_eq!(again.minute().unwrap(), *minute);
        for _ in *minute..ticks {
            again.step().unwrap();
        }
        let built = returns_after(&again, CLOSING);
        assert_eq!(kept.iter().take(3).collect::<Vec<_>>(), built.iter().take(3).collect::<Vec<_>>(), "the return walks, restored at minute {minute}");
        assert_eq!(digests_of(&again), end, "restored at minute {minute}");
    }
}

/// A Scenario of 100 people in `sleeping`, four toilets in `toilet` and two people at most on
/// each edge of the corridor (`layout_routing.max_agents_in_transit_by_edge`): many choices of a
/// toilet find every route full and record capacity waits.
fn edge_capacity_scenario() -> Vec<u8> {
    use serde_json::json;
    let fraction = |index: u64, step: u64| (index * step % 97) as f64 / 97.0;
    let profiles: Vec<serde_json::Value> = (1..=100_u64)
        .map(|index| {
            let mobility = if index % 5 == 0 { "assisted" } else { "independent" };
            json!({
                "group_id": format!("G{:03}", (index - 1) / 4 + 1),
                "id": format!("A{index:03}"),
                "initial_needs": {"fatigue": fraction(index, 29), "hunger": fraction(index, 53), "toilet_urgency": fraction(index, 37)},
                "initial_zone_id": "sleeping",
                "mobility": mobility,
                "provenance": {"generator": "synthetic-balanced-v1", "seed": 2026, "source_kind": "synthetic"},
                "rng_key": format!("profile:A{index:03}"),
                "schema_version": 2,
                "stress_sensitivity": fraction(index, 61),
                "support_need": fraction(index, 17) * 0.6,
            })
        })
        .collect();
    let toilet = |n: u64| json!({"capacity": 1, "id": format!("toilet_{n}"), "kind": "toilet", "working_units": 1, "zone_id": "toilet"});
    let edge = |from: &str, to: &str| json!({"closed": false, "from_zone_id": from, "id": format!("{from}_{to}"), "to_zone_id": to, "travel_minutes": 1});
    let zone = |id: &str, capacity: serde_json::Value, x: f64, y: f64| json!({"capacity": capacity, "display_x": x, "display_y": y, "id": id, "name": id});
    let capacities: serde_json::Map<String, serde_json::Value> =
        [("corridor", "desk"), ("corridor", "sleeping"), ("corridor", "toilet"), ("desk", "corridor"), ("sleeping", "corridor"), ("toilet", "corridor")]
            .iter()
            .map(|(from, to)| (format!("{from}_{to}"), json!(2)))
            .collect();
    serde_json::to_vec(&json!({
        "duration_minutes": 60,
        "facilities": [toilet(1), toilet(2), toilet(3), toilet(4)],
        "id": "edge_capacity",
        "model_configs": {
            "behavior": {"mode": "offline", "source_type": "assumption"},
            "layout_routing": {"max_agents_in_transit_by_edge": capacities, "schema_version": 1, "source_id": "ASM-A05-ROUTE-EDIT-V1", "source_type": "assumption"},
            "shared_operations": {"policy_version": "shared-operations-v1", "schema_version": 1},
            "staff_dynamics": {},
            "staff_operations": {},
        },
        "profiles": profiles,
        "provenance": {"description": "Synthetic test Scenario; values are illustrative, not measured."},
        "scheduled_events": [],
        "schema_version": 3,
        "seed": 2026,
        "staff": [{"id": "S01", "skills": ["support"], "zone_id": "toilet"}],
        "zone_edges": [edge("corridor", "desk"), edge("corridor", "sleeping"), edge("corridor", "toilet"), edge("desk", "corridor"), edge("sleeping", "corridor"), edge("toilet", "corridor")],
        "zones": [zone("corridor", json!(null), 1.0, 0.0), zone("desk", json!(8), 1.0, 1.0), zone("sleeping", json!(120), 0.0, 0.0), zone("toilet", json!(20), 2.0, 0.0)],
    }))
    .unwrap()
}

/// A Run that adds a toilet (`add_toilet`, its id `effect-toilet-…`) and is saved before the next
/// change of its world goes on, restored there, as the Run that never stopped (#665): the same
/// digests tick by tick, the log among them, the choice of a toilet recording its capacity waits
/// in the same order. The Run that never stopped holds the added toilet last in its table; the
/// restored one holds it by its ID, before `toilet_1`.
#[test]
fn a_run_restored_after_a_toilet_is_added_goes_on_as_the_run_did() {
    let entry = PlainRun::entry_of_json(&sheltersim_core::initial::entry(&edge_capacity_scenario()).unwrap()).unwrap();
    let mut run = PlainRun::of_entry(&entry).unwrap();
    run.advance(13).unwrap();
    let program = serde_json::json!({
        "schema_version": 1, "program_id": "manual-add_toilet", "narrative": "add a toilet", "source_text": "add a toilet",
        "simulation_start_minute": 13,
        "effects": [{
            "effect_id": "effect-1", "op": "add_toilet", "target_selector": {"kind": "zone", "target_id": "corridor"},
            "start_minute": 15, "end_minute": null, "parameters": {"count": 1}, "units": "toilet_stall",
            "source_id": "screen-builder-v1", "policy_dependencies": ["facility_capacity"], "reversible": true,
        }],
        "support_mode": "native",
        "compiler_provenance": {"compiler_kind": "manual", "compiler_version": "screen-builder-v1"},
    });
    run.apply_effect_program_json(&serde_json::to_vec(&program).unwrap()).unwrap();
    run.advance(3).unwrap();
    run.seal_stores().unwrap();
    let mut stored = Stored::default();
    flush(&run, &mut stored, false);
    let point = run.saved_point().unwrap().to_bytes();
    let mut again = restored(&entry, &point, &stored.pieces).unwrap();
    assert_eq!(again.world_parts().unwrap(), run.world_parts().unwrap());
    assert_eq!(digests_of(&again), digests_of(&run));
    let order =
        |run: &PlainRun| run.loaded.cell.with(|world| world.rows().unwrap().facilities.iter().map(|(id, _)| id.to_string()).collect::<Vec<_>>()).unwrap();
    assert!(order(&run).iter().any(|id| id.starts_with("effect-toilet-")), "{:?}", order(&run));
    let waits = |run: &PlainRun| run.loaded.cell.with(|world| world.log().unwrap().positions_of_type("zone_edge_capacity_wait").len()).unwrap();
    let waits_at_the_point = waits(&run);
    while run.minute().unwrap() < run.duration().unwrap() {
        let minute = run.minute().unwrap();
        run.step().unwrap();
        again.step().unwrap();
        assert_eq!(
            digests_of(&again),
            digests_of(&run),
            "after the tick of minute {minute}; the facilities: restored {:?}, went on {:?}",
            order(&again),
            order(&run)
        );
    }
    assert!(waits(&run) > waits_at_the_point, "no capacity wait after the saved point");
}

/// A Run started from a world in the middle of a Run (`rumor_texts.json`'s `rumor`, at minute 40,
/// whose log leaves actions open) holds the open actions its log leaves, as a Run restored there
/// does (`ActiveActions::of_log`), and goes on to minute 120 as that restored Run does (#667).
#[test]
fn a_run_started_from_a_world_with_open_actions_goes_on_as_the_run_restored_there() {
    use sheltersim_core::rules::action_lifecycle::ActiveActions;
    let entry = load::entry("rumor_texts", "rumor");
    let mut run = PlainRun::of_entry(&entry).unwrap();
    let start = run.minute().unwrap();
    assert_eq!(start, 40);
    let open = run.loaded.cell.with(|world| ActiveActions::of_log(&world.log().unwrap()).unwrap().len()).unwrap();
    assert!(open > 0, "the log of rumor leaves no action open");
    let point = run.saved_point().unwrap().to_bytes();
    let held = run.loaded.run.borrow().actions.len();
    let mut stored = Stored::default();
    flush(&run, &mut stored, true);
    let mut again = restored(&entry, &point, &stored.pieces).unwrap();
    assert_eq!(again.loaded.run.borrow().actions.len(), open);
    let end = 120;
    run.advance((end - start) as u64).unwrap();
    again.advance((end - start) as u64).unwrap();
    assert_eq!(run.minute().unwrap(), end);
    assert_eq!(again.minute().unwrap(), end);
    let (ours, metrics) = digests_of(&run);
    let (theirs, their_metrics) = digests_of(&again);
    let differ: Vec<&str> = ours.iter().zip(&theirs).filter(|(a, b)| a != b).map(|(a, _)| a.0).collect();
    assert!(
        held == open && differ.is_empty() && metrics == their_metrics,
        "the Run from the world holds {held} open actions, its log leaves {open}; at {end} the parts {differ:?} differ, the samples' digests {}",
        if metrics == their_metrics { "agree" } else { "differ" }
    );
}
