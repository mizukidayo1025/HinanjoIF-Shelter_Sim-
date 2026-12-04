//! The planning diagnostic of facility units (`scenario::service_capacity`) counts the units a Run
//! can use at once: a facility with a place on the floor plan serves one person at a time
//! (`rules::service::service_capacity`) in every world that holds `movement_v1`, which the core
//! makes from `facility_geometry` alone (`initial::namespaces`), with or without `movement_model`
//! (#737).

use crate::support;

use serde_json::Value;
use sheltersim_core::initial;
use sheltersim_core::plain::PlainRun;
use sheltersim_core::scenario::service_capacity::service_capacity_diagnostic;
use sheltersim_core::value::V;

use support::load;

/// The 100-person Scenario of `initial_worlds.json` (floor plan and `movement_model`), with every
/// toilet's capacity, working units and service points at 6, and `toilet_03` out of service: three
/// toilets of six units each.
fn three_large_toilets() -> Value {
    let case = load::data("initial_worlds")["initial_worlds"]["hundred"].clone();
    let mut scenario: Value = serde_json::from_str(case["scenario"].as_str().unwrap()).unwrap();
    for facility in scenario["facilities"].as_array_mut().unwrap() {
        if facility["kind"] == "toilet" {
            facility["capacity"] = serde_json::json!(6);
            facility["working_units"] = serde_json::json!(if facility["id"] == "toilet_03" { 0 } else { 6 });
        }
    }
    for point in scenario["model_configs"]["facility_geometry"]["service_points"].as_array_mut().unwrap() {
        point["service_capacity"] = serde_json::json!(6);
    }
    scenario
}

fn without(mut scenario: Value, keys: &[&str]) -> Value {
    for key in keys {
        scenario["model_configs"].as_object_mut().unwrap().remove(*key).unwrap_or_else(|| panic!("no {key}"));
    }
    scenario
}

/// The toilet row of the diagnostic: units and utilization.
fn toilet_row(scenario: &Value) -> (i64, f64, String) {
    let diagnostic = service_capacity_diagnostic(&V::from_json(scenario).unwrap()).unwrap();
    let json: Value = serde_json::from_slice(&diagnostic.to_json().unwrap()).unwrap();
    let row = json["services"].as_array().unwrap().iter().find(|row| row["service"] == "toilet").unwrap().clone();
    (row["units"].as_i64().unwrap(), row["utilization"].as_f64().unwrap(), row["status"].as_str().unwrap().to_owned())
}

/// The most people at the toilets at once over the Run's whole duration.
fn most_toilet_users(scenario: &Value) -> usize {
    let entry: Value = serde_json::from_slice(&initial::entry(&serde_json::to_vec(scenario).unwrap()).unwrap()).unwrap();
    let mut run = PlainRun::of_entry(&entry).unwrap();
    let duration = run.duration().unwrap();
    assert_eq!(run.advance(duration as u64).unwrap(), duration as u64);
    let mut most = 0;
    let mut index = 0;
    while let Some((sample, _, _)) = run.host.samples.sample(index).unwrap() {
        most = most.max(sample.toilet_active_users);
        index += 1;
    }
    assert!(index > 0);
    most
}

#[test]
fn a_floor_plan_without_a_movement_model_counts_one_unit_per_toilet_as_the_run_serves() {
    let with_model = three_large_toilets();
    let plan_only = without(three_large_toilets(), &["movement_model"]);
    let no_plan = without(three_large_toilets(), &["movement_model", "facility_geometry", "geometry_overlay", "spatial_constraints"]);

    // What the Run does: with the floor plan, one person per toilet whether or not the Scenario
    // has `movement_model`; without it, the six units of each toilet are used.
    let users_with_model = most_toilet_users(&with_model);
    let users_plan_only = most_toilet_users(&plan_only);
    let users_no_plan = most_toilet_users(&no_plan);
    eprintln!("most toilet users: with movement_model {users_with_model}, floor plan only {users_plan_only}, no floor plan {users_no_plan}");
    assert!(users_with_model <= 3);
    assert!(users_plan_only <= 3);
    assert!(users_no_plan > 3);

    // What the diagnostic says.
    let row_with_model = toilet_row(&with_model);
    let row_plan_only = toilet_row(&plan_only);
    eprintln!("diagnostic toilet (units, utilization, status): with movement_model {row_with_model:?}, floor plan only {row_plan_only:?}");
    assert_eq!(row_with_model.0, 3);
    // The Run of the floor plan alone also serves at most three at once.
    assert_eq!(row_plan_only, row_with_model, "the diagnostic counts units the Run never uses");
}
