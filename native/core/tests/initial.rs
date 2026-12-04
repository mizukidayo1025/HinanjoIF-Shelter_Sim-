//! The world of a Scenario at minute 0, built in the core (Issue #249): `initial::entry` of a
//! generated Scenario's canonical JSON (the sha256 of the entry's bytes), the world it loads at
//! minute 0 and after a day of ticks (the digests of its parts and of the metric samples), and the
//! Run's `model_versions` and evidence (`initial::model_versions`, `initial::evidence`, #301),
//! against the `expected` of `initial_worlds.json`. The values were recorded before #430 and pin
//! the core's output now.

use crate::support;

use std::rc::Rc;

use serde_json::Value;
use sheltersim_core::canonical;
use sheltersim_core::checkpoint::sha256_hex;
use sheltersim_core::initial;
use sheltersim_core::value::V;
use sheltersim_core::world::WorldCell;

use support::load::{self, Loaded};
use support::ticks::{metric_line, run as run_ticks};
use support::{Call, TestHost};

const WORLDS: [&str; 2] = ["twenty", "hundred"];

fn world_case(name: &str) -> Value {
    load::data("initial_worlds")["initial_worlds"][name].clone()
}

fn digests(loaded: &Loaded) -> Vec<(&'static str, String)> {
    loaded.cell.with(|world| canonical::run_digests(world)).unwrap().unwrap()
}

fn expected(document: &Value) -> Vec<(&'static str, String)> {
    const NAMES: [&str; 15] = [
        "agents",
        "zones",
        "zone_edges",
        "facilities",
        "staff",
        "support_requests",
        "active_tasks",
        "resources",
        "event_queue",
        "event_log",
        "id_counters",
        "metric_state",
        "model_configs",
        "model_state",
        "scalars",
    ];
    NAMES.iter().map(|name| (*name, document[*name].as_str().unwrap().to_owned())).collect()
}

fn metrics_digest(host: &TestHost) -> (usize, String) {
    let lines: Vec<Vec<u8>> = host
        .calls
        .iter()
        .filter_map(|call| match call {
            Call::Metric(sample, minute) => Some(metric_line(sample, *minute)),
            _ => None,
        })
        .collect();
    (lines.len(), sha256_hex(&lines.join(&b'\n')))
}

#[test]
fn the_core_builds_the_recorded_entry_and_runs_it_to_the_recorded_world() {
    for name in WORLDS {
        let case = world_case(name);
        let wanted = &case["expected"];
        let made = initial::entry(case["scenario"].as_str().unwrap().as_bytes()).unwrap_or_else(|error| panic!("{name}: {error}"));
        assert_eq!(made.len() as u64, wanted["entry_bytes"].as_u64().unwrap(), "{name}");
        assert_eq!(sha256_hex(&made), wanted["entry_sha256"].as_str().unwrap(), "{name}");

        let scenario = case["scenario"].as_str().unwrap().as_bytes();
        let versions: Value = serde_json::from_slice(&initial::model_versions(scenario).unwrap().to_json().unwrap()).unwrap();
        assert_eq!(versions, wanted["model_versions"], "{name}");
        assert_eq!(sha256_hex(&initial::evidence(scenario).unwrap()), wanted["evidence_sha256"].as_str().unwrap(), "{name}");

        let entry: Value = serde_json::from_slice(&made).unwrap();
        let loaded = Rc::new(load::loaded(&entry));
        assert_eq!(digests(&loaded), expected(&wanted["initial"]), "{name}");
        let mut host = load::following_host(&entry, &loaded);
        run_ticks(&loaded, &mut host, wanted["ticks"].as_i64().unwrap(), &mut |_, _| {});
        assert_eq!(digests(&loaded), expected(&wanted["world"]), "{name}");
        let (count, metrics) = metrics_digest(&host);
        assert_eq!(count as u64, wanted["metric_count"].as_u64().unwrap(), "{name}");
        assert_eq!(metrics, wanted["metrics"].as_str().unwrap(), "{name}");
    }
}

#[test]
fn the_core_builds_a_scenario_of_other_configs_and_its_records() {
    // No table of configs (#429): a Scenario the screen never makes is built all the same.
    let case = world_case("twenty");
    let mut scenario: Value = serde_json::from_str(case["scenario"].as_str().unwrap()).unwrap();
    scenario["model_configs"]["behavior"]["temperature"] = serde_json::json!(0.3);
    scenario["model_configs"].as_object_mut().unwrap().remove("population_context");
    let raw = serde_json::to_vec(&scenario).unwrap();
    let entry: Value = serde_json::from_slice(&initial::entry(&raw).unwrap()).unwrap();
    let policy = &entry["run"]["policies"]["controller"]["attrs"]["decisions"]["object"]["attrs"]["policy"]["object"]["attrs"];
    assert_eq!(policy["temperature"]["value"], serde_json::json!(0.3));
    let versions = initial::model_versions(&raw).unwrap();
    let wanted = case["expected"]["model_versions"].as_object().unwrap();
    let V::Map(versions) = versions else { panic!("not a map") };
    assert_eq!(versions.len(), wanted.len());
    assert_ne!(versions.get("policy:behavior").unwrap(), &V::Str(wanted["policy:behavior"].as_str().unwrap().into()));
    assert!(initial::evidence(&raw).is_ok());
}

#[test]
fn the_evidence_of_staff_configs_without_a_source_names_the_models_assumption() {
    // `staff` and `staff_dynamics` without `source_id` pass ScenarioSpec (#731): their
    // parameter rows take the installed model's assumption, as the configs' defaults do.
    let case = world_case("twenty");
    let mut scenario: Value = serde_json::from_str(case["scenario"].as_str().unwrap()).unwrap();
    scenario["model_configs"]["staff"] = serde_json::json!({"support_task_minutes": 5, "unresolved_after_minutes": 10});
    scenario["model_configs"]["staff_dynamics"] = serde_json::json!({"policy_version": "continuous-duty-fatigue-v1"});
    let raw = serde_json::to_vec(&scenario).unwrap();
    let evidence: Value = serde_json::from_slice(&initial::evidence(&raw).unwrap()).unwrap();
    let source = |path: &str| evidence["parameters"].as_array().unwrap().iter().find(|row| row["path"] == path).map(|row| row["source_id"].clone());
    assert_eq!(source("staff.support_task_minutes"), Some(serde_json::json!("ASM-STAFF-SUPPORT-LIFECYCLE-V1")));
    assert_eq!(source("staff_dynamics.rest_minutes"), Some(serde_json::json!("ASM-STAFF-DYNAMICS-V1")));
}

#[test]
fn what_is_not_a_scenario_is_an_error_not_a_panic() {
    let case = world_case("twenty");
    let text = case["scenario"].as_str().unwrap();
    let mut broken: Vec<Vec<u8>> = vec![b"".to_vec(), b"[]".to_vec(), b"{}".to_vec(), b"null".to_vec(), b"\xff".to_vec(), b"{\"seed\": \"1\"}".to_vec()];
    // The Scenario cut short at many places, and each top-level member made a wrong type.
    for end in (0..text.len()).step_by(997) {
        if text.is_char_boundary(end) {
            broken.push(text.as_bytes()[..end].to_vec());
        }
    }
    let scenario: Value = serde_json::from_str(text).unwrap();
    for key in scenario.as_object().unwrap().keys() {
        for wrong in [serde_json::json!(null), serde_json::json!("x"), serde_json::json!([1]), serde_json::json!({"a": 1})] {
            let mut changed = scenario.clone();
            changed[key.as_str()] = wrong;
            broken.push(serde_json::to_vec(&changed).unwrap());
        }
    }
    for raw in broken {
        let _ = initial::entry(&raw);
    }
}

/// A planned delivery to the ledger alone: a `resource_delivery` without a `shipment_id`.
fn ledger_delivery(sequence: i64) -> Value {
    serde_json::json!({
        "causation_id": null, "due_minute": 600, "event_type": "resource_delivery", "id": "delivery-water",
        "kind": "exogenous", "payload": {"quantity": 1000, "resource_id": "water_ml", "warehouse_id": "main_warehouse"},
        "priority": 0, "provenance": {"source_id": "ASM-STANDARD-PROVISIONING-V1", "source_type": "assumption"},
        "sequence": sequence, "source_id": "ASM-STANDARD-PROVISIONING-V1"
    })
}

/// Whether the world at minute 0 of `scenario` keeps `operational_events_v1`.
fn keeps_operational_events(scenario: &Value) -> bool {
    let entry: Value = serde_json::from_slice(&initial::entry(&serde_json::to_vec(scenario).unwrap()).unwrap()).unwrap();
    entry["world"]["model_state"].get("operational_events_v1").is_some()
}

#[test]
fn a_ledger_only_delivery_does_not_opt_into_operational_events() {
    // `operational_enabled` (#657): only the five H03 events, a resource_delivery with a
    // shipment_id, or model_configs.operational_events keep operational_events_v1.
    let mut scenario: Value = serde_json::from_str(world_case("hundred")["scenario"].as_str().unwrap()).unwrap();
    assert!(keeps_operational_events(&scenario), "the config opts in");
    scenario["model_configs"].as_object_mut().unwrap().remove("operational_events");
    assert!(!keeps_operational_events(&scenario), "no event and no config");
    let mut shipped = scenario.clone();
    let mut with_shipment = ledger_delivery(0);
    with_shipment["payload"]["shipment_id"] = serde_json::json!("water-shipment");
    shipped["scheduled_events"] = serde_json::json!([with_shipment]);
    assert!(keeps_operational_events(&shipped), "a shipment opts in");
    scenario["scheduled_events"] = serde_json::json!([ledger_delivery(0)]);
    assert!(!keeps_operational_events(&scenario), "a delivery without a shipment_id kept operational_events_v1");
}

#[test]
fn a_planned_sequence_that_leaves_no_next_sequence_is_refused_not_a_panic() {
    // The event counter starts one past the last planned sequence (#658). `ScenarioSpec` bounds a
    // planned event's `sequence` only from below, but the core's sequences are i64: past i64::MAX - 1
    // there is no next one, and the Scenario is refused for that, not with a panic or a counter
    // wrapped below zero.
    let mut scenario: Value = serde_json::from_str(world_case("hundred")["scenario"].as_str().unwrap()).unwrap();
    scenario["scheduled_events"] = serde_json::json!([ledger_delivery(i64::MAX - 1)]);
    let entry: Value = serde_json::from_slice(&initial::entry(&serde_json::to_vec(&scenario).unwrap()).unwrap()).unwrap();
    assert_eq!(entry["world"]["id_counters"]["event"], serde_json::json!(i64::MAX));
    scenario["scheduled_events"] = serde_json::json!([ledger_delivery(i64::MAX)]);
    let refused = initial::entry(&serde_json::to_vec(&scenario).unwrap()).err().map(|error| format!("{error:?}"));
    assert_eq!(refused.as_deref(), Some("Value(\"a planned event's sequence leaves no next event sequence\")"));
}

/// The coefficients of `body_dynamics` and `information_spread.query_threshold` the rules read
/// during the Run, each written as the int `0` (which the Scenario's checks accept as a number
/// within its range, and JSON keeps as `0`), run as `0.0` does: the Run reaches its end with the
/// same metric samples. Before, the Run stopped at the minute a rule first read one (#741).
#[test]
fn a_coefficient_written_as_an_int_runs_as_the_float_does() {
    use sheltersim_core::plain::PlainRun;
    const BODY: [&str; 15] = [
        "affect_transfer_rate",
        "relationship_trust_gain",
        "relationship_trust_decay_per_day",
        "cooperation_positive_gain",
        "cooperation_negative_reduction",
        "cooperation_reassurance_gain",
        "cooperation_discontent_reduction",
        "social_action_affect_transfer",
        "complaint_reassurance_gain",
        "complaint_discontent_reduction",
        "hygiene_support_relief",
        "correction_uncertainty_reduction",
        "correction_reassurance_gain",
        "caregiver_assistance_stress_relief",
        "language_access_uncertainty_relief",
    ];
    let case = world_case("hundred");
    let ran = |zero: Value| {
        let mut scenario: Value = serde_json::from_str(case["scenario"].as_str().unwrap()).unwrap();
        for name in BODY {
            scenario["model_configs"]["body_dynamics"][name] = zero.clone();
        }
        scenario["model_configs"]["information_spread"]["query_threshold"] = zero;
        let raw = serde_json::to_vec(&scenario).unwrap();
        let entry: Value = serde_json::from_slice(&initial::entry(&raw).unwrap()).unwrap();
        let mut run = PlainRun::of_entry(&entry).unwrap();
        let outcome = run.advance(1440).map_err(|stopped| format!("stopped at minute {} ({:?}): {:?}", stopped.minute, stopped.at, stopped.error));
        (outcome, run.host.metrics_digest())
    };
    let (float_outcome, float_metrics) = ran(serde_json::json!(0.0));
    assert_eq!(float_outcome, Ok(1440), "the float 0.0");
    let (int_outcome, int_metrics) = ran(serde_json::json!(0));
    assert_eq!(int_outcome, Ok(1440), "the int 0");
    assert_eq!(int_metrics, float_metrics);
}
