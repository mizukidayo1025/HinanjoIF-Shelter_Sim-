//! A facility that depends on another facility (`infrastructure.dependency_edges`) while an
//! equipment failure of it is active, when the facility it depends on loses or regains all its
//! units by a Scenario's plain `facility_outage` or `facility_recovery` (#683): a whole Run, on
//! a world the core makes of a Scenario (`initial::entry`).

use crate::support;

use serde_json::{json, Value};
use sheltersim_core::initial;
use sheltersim_core::plain::PlainRun;
use sheltersim_core::world::WorldCell;

use support::load;

/// The Scenario `twenty` of `initial_worlds.json` with `toilet_01` (3 units) depending on
/// `accessible_toilet_01` (1 unit), and the scheduled events given.
fn scenario(events: Value) -> Vec<u8> {
    let case = load::data("initial_worlds")["initial_worlds"]["twenty"].clone();
    let mut scenario: Value = serde_json::from_str(case["scenario"].as_str().unwrap()).unwrap();
    for facility in scenario["facilities"].as_array_mut().unwrap() {
        if facility["id"] == "toilet_01" {
            facility["capacity"] = json!(3);
            facility["working_units"] = json!(3);
        }
    }
    scenario["model_configs"]["infrastructure"] = json!({
        "cold_stress_per_minute": 0.001,
        "dependency_edges": [{"dependency_id": "accessible_toilet_01", "dependent_id": "toilet_01"}],
        "heat_stress_per_minute": 0.001,
        "policy_version": "infrastructure-events-v1",
        "schema_version": 1,
        "source_id": "ASM-A03-INFRASTRUCTURE-V1",
        "source_type": "assumption",
    });
    scenario["scheduled_events"] = events;
    serde_json::to_vec(&scenario).unwrap()
}

fn event(id: &str, sequence: i64, due: i64, event_type: &str, payload: Value) -> Value {
    json!({
        "causation_id": null, "due_minute": due, "event_type": event_type, "id": id, "kind": "exogenous",
        "payload": payload, "priority": 0, "provenance": {}, "sequence": sequence,
        "source_id": "SRC-OPERATOR-INITIAL-CONDITIONS",
    })
}

/// An equipment failure of 1 unit of `toilet_01` from `due` to minute 500.
fn failure(due: i64) -> Value {
    event("failure", 1, due, "equipment_failure", json!({"facility_id": "toilet_01", "outage_id": "eq-out-1", "units_out": 1, "until_minute": 500}))
}

/// What `toilet_01` went through: its working units and its receipts.
#[derive(Debug, PartialEq)]
struct Seen {
    /// At each of the minutes asked, in order.
    units: Vec<i64>,
    /// Its receipts (`facility_recovery_transition`) of a change of `accessible_toilet_01`: status,
    /// previous and new working units.
    receipts: Vec<(String, i64, i64)>,
}

/// The Run of the Scenario with the events to minute 600, and what `toilet_01` went through on the
/// way at each of `minutes` (in order).
fn run(events: Value, minutes: &[i64]) -> Seen {
    let entry: Value = serde_json::from_slice(&initial::entry(&scenario(events)).unwrap()).unwrap();
    let mut run = PlainRun::of_entry(&entry).unwrap();
    let mut units = Vec::new();
    for minute in minutes.iter().copied().chain([600]) {
        while run.minute().unwrap() < minute {
            run.step().unwrap_or_else(|error| panic!("minute {}: {error:?}", run.minute().unwrap()));
        }
        units.push(run.loaded.cell.with(|world| world.rows().unwrap().facilities.get("toilet_01").unwrap().working_units).unwrap());
    }
    units.pop();
    let receipts = run
        .loaded
        .cell
        .with(|world| {
            let log = world.log().unwrap();
            (0..log.len())
                .map(|index| {
                    let mut out = Vec::new();
                    assert!(log.write_record(index, &mut out).unwrap());
                    serde_json::from_slice::<Value>(&out).unwrap()["event"].clone()
                })
                .filter(|event| {
                    event["event_type"] == "facility_recovery_transition"
                        && event["payload"]["facility_id"] == "toilet_01"
                        && event["payload"]["component_id"] == "accessible_toilet_01"
                })
                .map(|event| {
                    let payload = &event["payload"];
                    (
                        payload["status"].as_str().unwrap().to_owned(),
                        payload["previous_working_units"].as_i64().unwrap(),
                        payload["working_units"].as_i64().unwrap(),
                    )
                })
                .collect()
        })
        .unwrap();
    Seen { units, receipts }
}

/// The failure alone: 2 units while it is on, 3 after its repair at minute 500.
#[test]
fn an_equipment_failure_takes_its_units_until_its_repair() {
    assert_eq!(run(json!([failure(5)]), &[10, 510]), Seen { units: vec![2, 3], receipts: Vec::new() });
}

/// The facility depended on loses its only unit at minute 20, the failure on: the dependent goes
/// out of service with it, as it does when a failure takes the unit, with its receipt, and the Run
/// goes on past the repair at minute 500.
#[test]
fn a_dependency_s_outage_to_zero_takes_the_failing_dependent_out_and_the_run_goes_on() {
    let events = json!([failure(5), event("outage", 2, 20, "facility_outage", json!({"facility_id": "accessible_toilet_01", "units_out": 1}))]);
    assert_eq!(run(events, &[10, 30]), Seen { units: vec![2, 0], receipts: vec![("degraded".to_owned(), 2, 0)] });
}

/// The reverse: the failure starts while the facility depended on is at zero, and that one
/// recovers at minute 20. The dependent comes back to what the failure leaves it, with its receipt,
/// and to all its units after the repair.
#[test]
fn a_dependency_s_recovery_from_zero_brings_the_failing_dependent_back_and_the_run_goes_on() {
    let events = json!([
        event("outage", 2, 2, "facility_outage", json!({"facility_id": "accessible_toilet_01", "units_out": 1})),
        failure(5),
        event("recovery", 3, 20, "facility_recovery", json!({"facility_id": "accessible_toilet_01", "units_restored": 1})),
    ]);
    assert_eq!(run(events, &[10, 30, 510]), Seen { units: vec![0, 2, 3], receipts: vec![("restored".to_owned(), 0, 2)] });
}
