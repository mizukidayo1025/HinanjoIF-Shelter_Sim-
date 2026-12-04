//! The EffectProgram of an intervention before it is scheduled, in the core (#304): the contract
//! (`sheltersim_core::program::EffectProgram`) reads each program of `tests/data/programs.json`, or
//! refuses it where the case is `refused`; its dump has the recorded sha256 of its canonical JSON
//! (`dump_sha256`, the approval's hash); and `program::validate` on the same world at the same
//! minute (`plain::PlainRun`, the browser's host) gives the recorded issues, in the same order and
//! texts. The values were recorded before #430 and pin the core's output now.
//!
//! The cases are the six operators the offline reading of a text makes, on `small_replay` and
//! `generated` of `tick_core.json` and on `operations`, a world with pending outages. A case marked
//! `unsupported` is one the browser does not check (another operator of the registry, or
//! parameters whose issue holds pydantic's text): the core refuses it.

use std::collections::BTreeMap;
use std::fs;

use serde_json::{json, Value};
use sheltersim_core::checkpoint::sha256_hex;
use sheltersim_core::error::Error;
use sheltersim_core::plain::PlainRun;
use sheltersim_core::program::EffectProgram;
use sheltersim_core::world::WorldCell;

fn read(name: &str) -> Vec<u8> {
    fs::read(format!("{}/tests/data/{name}.json", env!("CARGO_MANIFEST_DIR"))).unwrap()
}

fn run_to(run: &mut PlainRun, minute: i64) {
    while run.minute().unwrap() < minute {
        run.step().unwrap_or_else(|error| panic!("minute {}: {error:?}", run.minute().unwrap()));
    }
}

#[test]
fn the_core_reads_dumps_and_checks_each_program_as_recorded() {
    let fixture: Value = serde_json::from_slice(&read("programs")).unwrap();
    let mut files = BTreeMap::new();
    let mut runs: BTreeMap<String, PlainRun> = BTreeMap::new();
    let (mut refused, mut unsupported, mut checked, mut with_issues) = (0, 0, 0, 0);
    for case in fixture["cases"].as_array().unwrap() {
        let name = case["name"].as_str().unwrap();
        let world = case["world"].as_str().unwrap();
        let minute = case["minute"].as_i64().unwrap();
        let raw = serde_json::to_vec(&case["program"]).unwrap();
        let read = EffectProgram::of_json(&raw);
        if case["refused"].as_bool() == Some(true) {
            assert!(matches!(read, Err(Error::Value(_))), "{name}: {read:?}");
            refused += 1;
            continue;
        }
        let program = read.unwrap_or_else(|error| panic!("{name}: {error}"));
        assert_eq!(sha256_hex(&program.dump_json().unwrap()), case["dump_sha256"].as_str().unwrap(), "{name}");
        let file = fixture["files"][world].as_str().unwrap();
        let bytes = files.entry(file.to_owned()).or_insert_with(|| self::read(file));
        let run = runs.entry(world.to_owned()).or_insert_with(|| PlainRun::of_worlds_json(bytes, world).unwrap());
        run_to(run, minute);
        let before = run.digests().unwrap();
        let issues = run.validate_effect_program(&program);
        assert_eq!(run.digests().unwrap(), before, "{name}: the check changed the world");
        // What the checks refuse of a program on every world, `Effect::refusal` says before them
        // (#644): a preview answers with the reason.
        let refusal = program.effects.iter().find_map(|effect| effect.refusal());
        assert_eq!(refusal.is_some(), matches!(issues, Err(Error::Unsupported(_))), "{name}: {refusal:?} {issues:?}");
        if case["unsupported"].as_bool() == Some(true) {
            assert!(matches!(issues, Err(Error::Unsupported(_))), "{name}: {issues:?}");
            unsupported += 1;
            continue;
        }
        let expected: Vec<String> = case["issues"].as_array().unwrap().iter().map(|issue| issue.as_str().unwrap().to_owned()).collect();
        assert_eq!(issues.unwrap_or_else(|error| panic!("{name}: {error}")), expected, "{name}");
        checked += 1;
        with_issues += usize::from(!expected.is_empty());
    }
    assert_eq!((refused, unsupported), (10, 2));
    assert!(checked >= 35 && with_issues >= 25, "{checked} {with_issues}");
}

/// The world's digests by part (`canonical::run_digests`).
fn digests(run: &PlainRun) -> Value {
    let digests = run.loaded.cell.with(|world| sheltersim_core::canonical::run_digests(world)).unwrap().unwrap();
    Value::Object(digests.into_iter().map(|(part, digest)| (part.to_owned(), Value::from(digest))).collect())
}

/// A program is scheduled on the world as recorded (#305): the same `command_log` entry, the same
/// world after it and at the end of the Run; a program with issues is refused with the recorded
/// issues' text, the world as it was.
#[test]
fn the_core_schedules_each_program_as_recorded() {
    let fixture: Value = serde_json::from_slice(&read("programs")).unwrap();
    let (mut scheduled, mut refused) = (0, 0);
    for case in fixture["cases"].as_array().unwrap() {
        let name = case["name"].as_str().unwrap();
        let issues = match case["issues"].as_array() {
            Some(issues) if case["unsupported"].as_bool() != Some(true) => issues,
            _ => continue,
        };
        let world = case["world"].as_str().unwrap();
        let program = EffectProgram::of_json(&serde_json::to_vec(&case["program"]).unwrap()).unwrap();
        let mut run = PlainRun::of_worlds_json(&read(fixture["files"][world].as_str().unwrap()), world).unwrap();
        run_to(&mut run, case["minute"].as_i64().unwrap());
        let before = digests(&run);
        let applied = run.apply_effect_program(&program);
        if !issues.is_empty() {
            let texts: Vec<&str> = issues.iter().map(|issue| issue.as_str().unwrap()).collect();
            let expected = format!("EffectProgram could not be scheduled: {}", texts.join("; "));
            assert!(matches!(&applied, Err(Error::Value(text)) if *text == expected), "{name}: {applied:?}");
            assert_eq!(digests(&run), before, "{name}: a refused program changed the world");
            refused += 1;
            continue;
        }
        let expected = &case["scheduled"];
        let receipt = applied.unwrap_or_else(|error| panic!("{name}: {error}"));
        let command: Value = serde_json::from_slice(&receipt.command().to_json().unwrap()).unwrap();
        assert_eq!(command, expected["command"], "{name}");
        assert_eq!(digests(&run), expected["digests"], "{name}: after scheduling");
        let end = run.duration().unwrap();
        run_to(&mut run, end);
        assert_eq!(digests(&run), expected["end_digests"], "{name}: at the end");
        scheduled += 1;
    }
    assert!(scheduled >= 10 && refused >= 20, "{scheduled} {refused}");
}

/// A program the screen builds from the catalog (#584): its operator, a target of the world, the
/// parameters given, its start, its end where the operator has one; built as the screen builds it
/// (`compiler_kind` `manual`).
fn built(entry: &Value, target: &Value, parameters: Value, minute: i64) -> EffectProgram {
    let op = entry["op"].as_str().unwrap();
    let end = if entry["timed"].as_bool().unwrap() { json!(minute + 30) } else { Value::Null };
    let program = json!({
        "schema_version": 1,
        "program_id": format!("manual-{op}"),
        "narrative": entry["label"],
        "source_text": entry["label"],
        "simulation_start_minute": minute,
        "effects": [{
            "effect_id": "effect-1",
            "op": op,
            "target_selector": target,
            "start_minute": minute,
            "end_minute": end,
            "parameters": parameters,
            "units": entry["units"][0],
            "source_id": "screen-builder-v1",
            "policy_dependencies": entry["required_policies"],
            "reversible": true,
        }],
        "support_mode": "native",
        "compiler_provenance": {"compiler_kind": "manual", "compiler_version": "screen-builder-v1"},
    });
    EffectProgram::of_json(&serde_json::to_vec(&program).unwrap()).unwrap()
}

/// The catalog the screen builds an intervention from (`program::catalog`, #584) lists each
/// operator the core schedules once, with the registry's ranges of the parameters it asks for:
/// a program built from it at the bounds is checked on a world, and one past them is refused as a
/// parameter its model refuses.
#[test]
fn the_catalog_lists_what_the_core_schedules_with_the_ranges_it_checks() {
    use sheltersim_core::program::{catalog, supports};
    let catalog: Value = serde_json::from_slice(&catalog().unwrap().to_json().unwrap()).unwrap();
    let entries = catalog.as_array().unwrap();
    let ops: Vec<&str> = entries.iter().map(|entry| entry["op"].as_str().unwrap()).collect();
    assert_eq!(ops.len(), 6, "{ops:?}");
    assert!(ops.iter().all(|op| supports(op)) && ops.iter().collect::<std::collections::BTreeSet<_>>().len() == ops.len(), "{ops:?}");
    let fixture: Value = serde_json::from_slice(&read("programs")).unwrap();
    let mut run = PlainRun::of_worlds_json(&read(fixture["files"]["operations"].as_str().unwrap()), "operations").unwrap();
    run_to(&mut run, 10);
    let mut bounds = 0;
    for entry in entries {
        let op = entry["op"].as_str().unwrap();
        assert!(!entry["label"].as_str().unwrap().is_empty() && entry["units"].as_array().unwrap().len() == 1, "{op}");
        // A target of a recorded case of the operator on the world.
        let target = fixture["cases"]
            .as_array()
            .unwrap()
            .iter()
            .find(|case| case["world"] == "operations" && case["program"]["effects"][0]["op"] == op)
            .map(|case| case["program"]["effects"][0]["target_selector"].clone())
            .unwrap_or_else(|| panic!("{op}: no recorded case"));
        let least: serde_json::Map<String, Value> = entry["parameters"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|parameter| parameter["required"] == true)
            .map(|parameter| (parameter["name"].as_str().unwrap().to_owned(), parameter["minimum"].clone()))
            .collect();
        // `Effect::refusal` refuses the parameters the checks refuse (#644).
        let mut checked = |parameters: Value| {
            let program = built(entry, &target, parameters, 10);
            let issues = run.validate_effect_program(&program);
            assert_eq!(program.effects[0].refusal().is_some(), matches!(issues, Err(Error::Unsupported(_))), "{op}: {issues:?}");
            issues
        };
        assert!(checked(Value::Object(least.clone())).is_ok(), "{op}: the least values");
        for parameter in entry["parameters"].as_array().unwrap() {
            let name = parameter["name"].as_str().unwrap();
            match parameter["type"].as_str().unwrap() {
                "integer" => {
                    let (low, high) = (parameter["minimum"].as_i64().unwrap(), parameter["maximum"].as_i64().unwrap());
                    for (value, accepted) in [(low, true), (high, true), (low - 1, false), (high + 1, false)] {
                        let mut parameters = least.clone();
                        parameters.insert(name.to_owned(), json!(value));
                        let issues = checked(Value::Object(parameters));
                        assert_eq!(!matches!(issues, Err(Error::Unsupported(_))), accepted, "{op}.{name}={value}: {issues:?}");
                        bounds += 1;
                    }
                }
                "boolean" => {
                    let mut parameters = least.clone();
                    parameters.insert(name.to_owned(), json!(true));
                    assert!(checked(Value::Object(parameters)).is_ok(), "{op}.{name}");
                }
                other => panic!("{op}.{name}: a parameter of type {other} the builder cannot show"),
            }
        }
    }
    assert_eq!(bounds, 4 * 5);
}

/// The working units of a facility of the world now.
fn working_units(run: &PlainRun, facility_id: &str) -> i64 {
    run.loaded.cell.with(|world| world.rows().unwrap().facilities.get(facility_id).unwrap().working_units).unwrap()
}

/// A `facility_outage` whose `end_minute` is the Run's duration lasts to the end of the Run (#622):
/// `validate` gives no issues, so `schedule` writes it, with its start event only, as an expiry at
/// the duration would be outside the Run. The facility's units stay down to the end. One that ends
/// a minute sooner has its expiry event too, and the units are back at the end.
#[test]
fn a_facility_outage_to_the_end_of_the_run_is_scheduled_without_an_expiry_event() {
    let fixture: Value = serde_json::from_slice(&read("programs")).unwrap();
    let bytes = read(fixture["files"]["generated"].as_str().unwrap());
    let program = |end: i64| {
        let program = json!({
            "schema_version": 1,
            "program_id": format!("outage-to-{end}"),
            "narrative": "toilet outage",
            "source_text": "toilet outage",
            "simulation_start_minute": 0,
            "effects": [{
                "effect_id": "effect-1",
                "op": "facility_outage",
                "target_selector": {"kind": "facility", "target_id": "toilet_01"},
                "start_minute": 30,
                "end_minute": end,
                "parameters": {"units": 1},
                "units": "facility_unit",
                "source_id": "screen-builder-v1",
                "policy_dependencies": ["facility_capacity"],
                "reversible": true,
            }],
            "support_mode": "native",
            "compiler_provenance": {"compiler_kind": "manual", "compiler_version": "screen-builder-v1"},
        });
        EffectProgram::of_json(&serde_json::to_vec(&program).unwrap()).unwrap()
    };
    let duration = PlainRun::of_worlds_json(&bytes, "generated").unwrap().duration().unwrap();
    for (end, events, restored) in [(duration - 1, 2, true), (duration, 1, false)] {
        let mut run = PlainRun::of_worlds_json(&bytes, "generated").unwrap();
        let before = working_units(&run, "toilet_01");
        let program = program(end);
        assert_eq!(run.validate_effect_program(&program).unwrap(), Vec::<String>::new(), "end_minute {end}");
        let receipt = run.apply_effect_program(&program).unwrap_or_else(|error| panic!("end_minute {end}: {error:?}"));
        assert_eq!(receipt.event_ids.len(), events, "end_minute {end}");
        run_to(&mut run, 31);
        assert_eq!(working_units(&run, "toilet_01"), before - 1, "end_minute {end}: after the start");
        run_to(&mut run, duration);
        assert_eq!(working_units(&run, "toilet_01"), if restored { before } else { before - 1 }, "end_minute {end}: at the end");
    }
}

// ---- The minute a facility outage ends ------------------------------------------------------------

/// A program of `facility_outage` effects of `toilet_01`, each `(effect ID, units, start, end)`,
/// built as the screen builds it.
fn toilet_outages(program_id: &str, minute: i64, effects: &[(&str, i64, i64, i64)]) -> EffectProgram {
    let effects: Vec<Value> = effects
        .iter()
        .map(|(id, units, start, end)| {
            json!({
                "effect_id": id,
                "op": "facility_outage",
                "target_selector": {"kind": "facility", "target_id": "toilet_01"},
                "start_minute": start,
                "end_minute": end,
                "parameters": {"units": units},
                "units": "facility_unit",
                "source_id": "screen-builder-v1",
                "policy_dependencies": ["facility_capacity"],
                "reversible": true,
            })
        })
        .collect();
    let program = json!({
        "schema_version": 1,
        "program_id": program_id,
        "narrative": "toilet outage",
        "source_text": "toilet outage",
        "simulation_start_minute": minute,
        "effects": effects,
        "support_mode": "native",
        "compiler_provenance": {"compiler_kind": "manual", "compiler_version": "screen-builder-v1"},
    });
    EffectProgram::of_json(&serde_json::to_vec(&program).unwrap()).unwrap()
}

/// The exported world `entry` with `toilet_01` given `units` installed and working units.
fn with_toilet_units(mut entry: Value, units: i64) -> Value {
    let toilet = entry["world"]["facilities"].as_array_mut().unwrap().iter_mut().find(|facility| facility["id"] == "toilet_01").unwrap();
    toilet["capacity"] = json!(units);
    toilet["working_units"] = json!(units);
    entry
}

/// The world `operations` with `toilet_01` given `units` units and its Scenario's outage of one of
/// them moved to [outage, recovery).
fn operations_with_outage(units: i64, outage: i64, recovery: i64) -> PlainRun {
    let fixture: Value = serde_json::from_slice(&read("programs")).unwrap();
    let mut entry = with_toilet_units(fixture["worlds"]["operations"].clone(), units);
    for event in entry["world"]["event_queue"].as_array_mut().unwrap() {
        match event["event_id"].as_str().unwrap() {
            "region-condition-001-facility_outage" => event["due_minute"] = json!(outage),
            "region-condition-002-facility_recovery" => event["due_minute"] = json!(recovery),
            _ => {}
        }
    }
    PlainRun::of_entry(&entry).unwrap()
}

/// The logged type, status and detail of each event given, in the order given.
fn logged(run: &PlainRun, ids: &[&str]) -> Vec<(String, String, Option<String>)> {
    run.loaded
        .cell
        .with(|world| {
            let log = world.log().unwrap();
            ids.iter()
                .map(|id| {
                    let record = log.record(log.index_of(id).unwrap_or_else(|| panic!("no record of {id}"))).unwrap().unwrap();
                    (record.event.event_type.to_string(), record.status.as_str().to_owned(), record.detail.map(|detail| detail.to_string()))
                })
                .collect()
        })
        .unwrap()
}

/// Two `facility_outage` effects of one program back to back (the second starts at the minute the
/// first ends, with fewer units out): `validate` takes the first as over at that minute and gives
/// no issues, so each takes its own units in its window (#679).
#[test]
fn back_to_back_facility_outages_of_one_program_each_take_effect() {
    let fixture: Value = serde_json::from_slice(&read("programs")).unwrap();
    let entry = PlainRun::entry_of_worlds_json(&read(fixture["files"]["generated"].as_str().unwrap()), "generated").unwrap();
    let mut run = PlainRun::of_entry(&with_toilet_units(entry, 3)).unwrap();
    let program = toilet_outages("back-to-back-outages", 0, &[("effect-1", 2, 100, 200), ("effect-2", 1, 200, 300)]);
    assert_eq!(run.validate_effect_program(&program).unwrap(), Vec::<String>::new());
    let receipt = run.apply_effect_program(&program).unwrap();
    let mut seen = Vec::new();
    for minute in [150, 250, 330] {
        run_to(&mut run, minute);
        seen.push((minute, working_units(&run, "toilet_01")));
    }
    let ids: Vec<&str> = receipt.event_ids.iter().map(|id| &**id).collect();
    let records = logged(&run, &ids);
    assert_eq!(seen, vec![(150, 1), (250, 2), (330, 3)], "{records:#?}");
    assert!(records.iter().all(|(_, status, _)| status == "applied"), "{records:#?}");
}

/// A Scenario's outage of 1 of 3 units over [100, 200), and an intervention that takes 1 more over
/// [160, 200): it ends at the minute of the Scenario's recovery, which `validate` takes as outside
/// its window. Both are over after it, and the toilet has its 3 units again (#680).
#[test]
fn a_scenario_recovery_at_the_end_of_an_intervention_outage_restores_its_unit() {
    let mut run = operations_with_outage(3, 100, 200);
    run_to(&mut run, 150);
    assert_eq!(working_units(&run, "toilet_01"), 2, "the Scenario's outage is on");
    let program = toilet_outages("outage-to-the-recovery", 150, &[("effect-1", 1, 160, 200)]);
    assert_eq!(run.validate_effect_program(&program).unwrap(), Vec::<String>::new());
    run.apply_effect_program(&program).unwrap();
    run_to(&mut run, 170);
    assert_eq!(working_units(&run, "toilet_01"), 1, "both outages are on");
    run_to(&mut run, 250);
    let records = logged(&run, &["region-condition-002-facility_recovery"]);
    assert_eq!(working_units(&run, "toilet_01"), 3, "both outages are over: {records:?}");
}

/// A toilet of 1 unit: an intervention's outage ends at minute 100, where the Scenario's outage over
/// [100, 200) starts. The Scenario's outage takes the unit in its window and its recovery gives it
/// back (#680).
#[test]
fn a_scenario_outage_at_the_end_of_an_intervention_outage_takes_its_unit() {
    let mut run = operations_with_outage(1, 100, 200);
    // The first minute at which no one is using the toilet, so the program has no issues.
    let start = (1..60)
        .find(|minute| {
            run_to(&mut run, *minute);
            run.validate_effect_program(&toilet_outages("outage-to-the-outage", *minute, &[("effect-1", 1, *minute, 100)])).unwrap().is_empty()
        })
        .expect("a minute at which the program has no issues");
    run.apply_effect_program(&toilet_outages("outage-to-the-outage", start, &[("effect-1", 1, start, 100)])).unwrap();
    run_to(&mut run, start + 1);
    assert_eq!(working_units(&run, "toilet_01"), 0, "the intervention's outage is on");
    run_to(&mut run, 150);
    let ids = ["region-condition-001-facility_outage", "region-condition-002-facility_recovery"];
    assert_eq!(working_units(&run, "toilet_01"), 0, "the Scenario's outage is on: {:?}", logged(&run, &ids[..1]));
    run_to(&mut run, 250);
    let records = logged(&run, &ids);
    assert_eq!(working_units(&run, "toilet_01"), 1, "{records:?}");
    assert!(records.iter().all(|(_, status, _)| status == "applied"), "{records:?}");
}
