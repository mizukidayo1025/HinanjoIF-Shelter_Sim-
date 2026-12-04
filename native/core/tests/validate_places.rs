//! The validators of `movement_v1`, `geometry_overlay_v1`, `facility_queues_v1`,
//! `temporary_spaces_v1` and `shared_operations_v1` (`sheltersim_core::validate`, #250, #350): each
//! broken world of `validate_places.json` and `validate_shared_operations.json` gives the recorded
//! first error, class and text, at each entry point, and each valid one passes. The cases were
//! recorded before #430 and pin the core's output now.

use crate::support;

use support::validate;

#[test]
fn movement_overlay_queues_and_spaces_give_the_recorded_errors() {
    assert!(validate::check_file("validate_places") >= 200);
}

#[test]
fn shared_operations_and_their_history_give_the_recorded_errors() {
    assert!(validate::check_file("validate_shared_operations") >= 50);
}

// ---- The bounds, on worlds too large for a fixture --------------------------------------------
//
// A state past one of the bounds is too large to record (100,001 queue requests, 10,001 bed
// reservations, ...), so these change a case's loaded world here and expect the rule's text,
// which the cases above record for the same rule.

use std::sync::Arc;

use indexmap::IndexMap;
use sheltersim_core::row::ValueRow;
use sheltersim_core::validate::{self as core_validate, py_str, Options};
use sheltersim_core::value::V;
use sheltersim_core::world::World;

fn change(world: &World, name: &str, edit: impl FnOnce(&mut IndexMap<Arc<str>, V>)) {
    let mut row = world.row_mut::<ValueRow>(name).unwrap_or_else(|error| panic!("{name} is no value: {error}"));
    let V::Map(map) = &mut row.0 else { panic!("{name} is not a dict") };
    edit(map);
}

fn raised(world: &World, history: bool) -> Option<(String, String)> {
    core_validate::extensions(world, history).err().map(|error| (validate::class_of(&error), py_str(&error)))
}

fn value_error(text: &str) -> Option<(String, String)> {
    Some(("ValueError".to_owned(), text.to_owned()))
}

fn copies(count: usize, item: &V) -> V {
    V::Map((0..count).map(|index| (Arc::from(format!("k{index}").as_str()), item.clone())).collect())
}

#[test]
fn temporary_spaces_past_their_bounds() {
    let world = validate::world_of("validate_places", "spaces_schema_version_true");
    change(&world, "temporary_spaces_v1", |state| {
        state.insert(Arc::from("spaces"), copies(257, &V::Int(0)));
    });
    assert_eq!(raised(&world, true), value_error("temporary_spaces_v1 has an invalid exact schema"));
    let world = validate::world_of("validate_places", "spaces_schema_version_true");
    change(&world, "temporary_spaces_v1", |state| {
        state.insert(Arc::from("history"), V::List(vec![V::Int(0); 20_001]));
    });
    assert_eq!(raised(&world, true), value_error("temporary_spaces_v1 has an invalid exact schema"));
}

#[test]
fn facility_queues_past_their_bound() {
    let world = validate::world_of("validate_places", "queues_schema_version_true");
    change(&world, "facility_queues_v1", |state| {
        state.insert(Arc::from("requests"), copies(100_001, &V::Int(0)));
    });
    assert_eq!(raised(&world, true), value_error("facility_queues_v1 has an invalid exact schema"));
}

#[test]
fn the_overlay_past_its_bounds() {
    let reservation = |map: &IndexMap<Arc<str>, V>| map["bed_reservations"].clone();
    let world = validate::world_of("validate_places", "overlay_valid_reservation");
    change(&world, "geometry_overlay_v1", |state| {
        let V::Map(one) = reservation(state) else { panic!() };
        let row = one.values().next().unwrap().clone();
        state.insert(Arc::from("bed_reservations"), copies(10_001, &row));
    });
    assert_eq!(raised(&world, true), value_error("geometry_overlay_v1 exceeds its bounded bed reservation limit"));
    let world = validate::world_of("validate_places", "overlay_valid_admission");
    change(&world, "geometry_overlay_v1", |state| {
        let V::Map(one) = state["room_admissions"].clone() else { panic!() };
        let row = one.values().next().unwrap().clone();
        state.insert(Arc::from("room_admissions"), copies(10_001, &row));
    });
    assert_eq!(raised(&world, true), value_error("geometry_overlay_v1 exceeds its bounded room admission limit"));
    let world = validate::world_of("validate_places", "overlay_valid_route_modifier");
    change(&world, "geometry_overlay_v1", |state| {
        let V::Map(routes) = &mut state[&Arc::from("route_modifiers")] else { panic!() };
        let V::Map(route) = routes.values_mut().next().unwrap() else { panic!() };
        let V::Map(modifiers) = route["modifiers"].clone() else { panic!() };
        let record = modifiers.values().next().unwrap().clone();
        route.insert(Arc::from("modifiers"), copies(257, &record));
    });
    assert_eq!(raised(&world, true), value_error("geometry_overlay_v1 exceeds its bounded override limit"));
}

#[test]
fn shared_operations_past_their_history_bound() {
    // A tick reads the records since the previous tick, which validate; the whole history is past
    // its bound. The whole replay meets the model's own bound first.
    let world = validate::world_of("validate_shared_operations", "shared_truncated_text");
    change(&world, "shared_operations_v1", |state| {
        let V::List(history) = &mut state[&Arc::from("history")] else { panic!() };
        let first = history[0].clone();
        let mut longer = vec![first; 20_000];
        longer.append(history);
        *history = longer;
    });
    assert_eq!(raised(&world, false), value_error("shared_operations_v1 history is over limit or out of time order"));
    assert_eq!(raised(&world, true), value_error("shared_operations_v1 has an invalid exact schema"));
    let tick = core_validate::world(&world, &Options { history: false, in_flight: None });
    assert_eq!(tick.err().map(|error| py_str(&error)).as_deref(), Some("invalid simulator extension state"));
}

// ---- A truncated history whose first retained record of a request is its requeue ----------------
//
// The writer (`rules::common_operations::record_other`, `write_record`) drops the oldest records
// once the history is at its bound, whatever request they belong to. A request requeued
// (`staff_support_continuity` `requeued`) and then assigned again, or carried on to its end, keeps
// its requeue in the history after its `requested` and `assigned` records are dropped (#656).

use serde_json::{json, Value};

const REQUEST: &str = "support-464131df94b1012ff8261017";

/// A care transition of A001's request after its requeue: its record and the log's applied event.
fn care_transition(event_id: &str, minute: i64, status: &str, causation: &str, sequence: i64) -> (Value, Value) {
    let observation = if status == "completed" { "not_measured" } else { "not_applicable" };
    let record = json!({
        "agent_id": "A001",
        "causation_id": causation,
        "event_id": event_id,
        "event_type": "care_support_transition",
        "household_id": "H000001",
        "minute": minute,
        "outcome_observation": observation,
        "record_type": "care",
        "request_id": REQUEST,
        "schema_version": 1,
        "source_ids": ["ASM-CARE-TRANSITION-PRODUCER-V1", "ASM-STAFF-SUPPORT-LIFECYCLE-V1"],
        "staff_id": "staff_001",
        "state_changes": [],
        "status": status,
        "support_kind": "emotional_support",
    });
    let logged = json!({
        "detail": format!("care transition {status} recorded after state application"),
        "event": {
            "causation_id": causation,
            "due_minute": minute,
            "event_id": event_id,
            "event_type": "care_support_transition",
            "kind": "endogenous",
            "payload": record.clone(),
            "priority": 0,
            "provenance": {
                "policy_version": "applied-care-transition-v1",
                "source_id": "ASM-CARE-TRANSITION-PRODUCER-V1",
                "source_type": "assumption",
            },
            "sequence": sequence,
            "source_id": "ASM-CARE-TRANSITION-PRODUCER-V1",
        },
        "realized_minute": minute,
        "status": "applied",
    });
    (record, logged)
}

/// The requeued world (`shared_continuity_requeued_head`: A001's request requested, assigned, then
/// requeued at minute 13 as `continuity-1`), with A001's later care transitions appended, and the
/// head and support request row moved to `head` (None: no head, the request resolved).
fn requeued_then(transitions: &[(&str, i64, &str, &str, i64)], head: Option<(&str, i64, &str)>) -> Value {
    let mut files = validate::Files::default();
    let mut entry = files.entry("validate_shared_operations", "shared_continuity_requeued_head");
    let world = &mut entry["world"];
    for &(event_id, minute, status, causation, sequence) in transitions {
        let (record, logged) = care_transition(event_id, minute, status, causation, sequence);
        world["model_state"]["shared_operations_v1"]["history"].as_array_mut().unwrap().push(record);
        world["event_log"].as_array_mut().unwrap().push(logged);
    }
    world["id_counters"]["event"] = json!(100);
    let heads = world["model_state"]["shared_operations_v1"]["support_requests"].as_object_mut().unwrap();
    match head {
        Some((status, minute, latest)) => {
            let saved = heads.get_mut(REQUEST).unwrap();
            saved["status"] = json!(status);
            saved["updated_minute"] = json!(minute);
            saved["latest_event_id"] = json!(latest);
        }
        None => {
            heads.remove(REQUEST);
        }
    }
    let rows = world["support_requests"].as_array_mut().unwrap();
    let row = rows.iter_mut().find(|row| row["id"] == REQUEST).unwrap();
    row["assigned_staff_id"] = json!("staff_001");
    row["task_id"] = json!("staff-support-75");
    if head.is_some() {
        row["status"] = json!("assigned");
    } else {
        row["status"] = json!("resolved");
        row["resolved_minute"] = json!(15);
        let agents = world["agents"].as_array_mut().unwrap();
        let agent = agents.iter_mut().find(|agent| agent["profile"]["id"] == "A001").unwrap();
        agent["support_request_id"] = Value::Null;
        world["active_tasks"].as_array_mut().unwrap().retain(|task| task["id"] != "staff-support-75");
        let staff = world["staff"].as_array_mut().unwrap();
        let member = staff.iter_mut().find(|member| member["id"] == "staff_001").unwrap();
        member["active_task_id"] = Value::Null;
        member["work_queue"] = json!([]);
        member["busy_until"] = json!(0);
    }
    entry
}

/// The history as the writer leaves it once its oldest records are dropped: every record before
/// A001's requeue (`continuity-1`) gone, `history_truncated` set.
fn truncated_before_requeue(mut entry: Value) -> Value {
    let shared = &mut entry["world"]["model_state"]["shared_operations_v1"];
    let history = shared["history"].as_array_mut().unwrap();
    let first = history.iter().position(|record| record["event_id"] == "continuity-1").unwrap();
    history.drain(..first);
    assert_eq!(history[0]["event_id"], "continuity-1");
    shared["history_truncated"] = json!(true);
    entry
}

/// What the whole history's check, a tick's check and a candidate's check give for an entry.
fn all_entries(entry: &Value) -> Vec<(&'static str, Option<String>)> {
    let world = validate::load_entry(entry).unwrap();
    let text = |result: Result<(), sheltersim_core::error::Error>| result.err().map(|error| format!("{}: {}", validate::class_of(&error), py_str(&error)));
    vec![
        ("extensions(history)", text(core_validate::extensions(&world, true))),
        ("extensions(tick)", text(core_validate::extensions(&world, false))),
        ("candidate", text(core_validate::candidate(&world))),
    ]
}

fn all_pass() -> Vec<(&'static str, Option<String>)> {
    vec![("extensions(history)", None), ("extensions(tick)", None), ("candidate", None)]
}

const REASSIGNED: [(&str, i64, &str, &str, i64); 1] = [("care-support-transition-90", 14, "assigned", "staff-support-75", 90)];
const COMPLETED: [(&str, i64, &str, &str, i64); 3] = [
    ("care-support-transition-90", 14, "assigned", "staff-support-75", 90),
    ("care-support-transition-91", 14, "started", "staff-support-75", 91),
    ("care-support-transition-92", 15, "completed", "staff-support-complete-89", 92),
];

#[test]
fn a_reassigned_request_whose_requeue_is_its_first_retained_record_validates() {
    let full = requeued_then(&REASSIGNED, Some(("assigned", 14, "care-support-transition-90")));
    // The whole history validates: the world is one the writer can make.
    assert_eq!(all_entries(&full), all_pass());
    assert_eq!(all_entries(&truncated_before_requeue(full)), all_pass());
}

#[test]
fn a_completed_request_whose_requeue_is_its_first_retained_record_validates() {
    let full = requeued_then(&COMPLETED, None);
    assert_eq!(all_entries(&full), all_pass());
    assert_eq!(all_entries(&truncated_before_requeue(full)), all_pass());
}

#[test]
fn a_requeue_that_is_a_request_s_first_retained_record_still_checks_what_follows_it() {
    let history_gives = |entry: &Value| all_entries(entry)[0].1.clone();
    // The transition after the requeue is out of order: a requeued request is not started yet.
    let out_of_order = [("care-support-transition-90", 14, "completed", "staff-support-complete-89", 90)];
    let entry = truncated_before_requeue(requeued_then(&out_of_order, None));
    assert_eq!(history_gives(&entry).as_deref(), Some("ValueError: support lifecycle transition is out of order"));
    // The record after the requeue is of another resident.
    let mut entry = truncated_before_requeue(requeued_then(&COMPLETED, None));
    for record in entry["world"]["model_state"]["shared_operations_v1"]["history"].as_array_mut().unwrap() {
        if record["event_type"] == "care_support_transition" && record["request_id"] == REQUEST {
            record["agent_id"] = json!("A002");
        }
    }
    for logged in entry["world"]["event_log"].as_array_mut().unwrap() {
        if logged["event"]["event_type"] == "care_support_transition" && logged["event"]["sequence"].as_i64() >= Some(90) {
            logged["event"]["payload"]["agent_id"] = json!("A002");
        }
    }
    assert_eq!(history_gives(&entry).as_deref(), Some("ValueError: support request identity changed during its lifecycle"));
    // The head went on, but to another resident's.
    let mut entry = truncated_before_requeue(requeued_then(&REASSIGNED, Some(("assigned", 14, "care-support-transition-90"))));
    entry["world"]["model_state"]["shared_operations_v1"]["support_requests"][REQUEST]["agent_id"] = json!("A002");
    assert_eq!(history_gives(&entry).as_deref(), Some("ValueError: truncated support continuity does not match the active request"));
    // The requeue is the request's last retained record, and no head is at it (the cases
    // `shared_truncated_continuity` and `shared_truncated_continuity_unknown` record the same).
    let mut entry = truncated_before_requeue(requeued_then(&[], None));
    entry["world"]["model_state"]["shared_operations_v1"]["history"].as_array_mut().unwrap().truncate(1);
    assert_eq!(history_gives(&entry).as_deref(), Some("ValueError: support continuity must follow an active care transition"));
}
