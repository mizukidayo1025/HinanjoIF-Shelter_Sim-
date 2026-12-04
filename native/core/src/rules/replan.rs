//! The new routes of the update phase (`rules::tick::update::replan_journeys`): the people whose
//! route changed under them, in the order the walk returned them.
//!
//! Each person is two steps. Their old trip stops (`stop`), and then a new route is planned from
//! where that left them (`second_step`), reading what the stop wrote: their zone, and that nobody
//! counts them as on the way. A refusal before the first stop says Unsupported, with nothing
//! changed; past it, a stop is written, and a refusal fails the tick. See
//! docs/rust-port/lanes/l3-movement.md.
//!
//! The old trip's event and a support's previous completion leave the world's queue through the
//! world's writer (`kit::Events::settle`), which gives back the serials of the slots it took out
//! for the host (`Host::slots_changed`). A support whose staff the person can no longer reach ends
//! in a continuity receipt, written to the log here; projecting it into `shared_operations_v1`
//! reads the log's records through the host (`Host::find_record`), so `second_step` hands it back
//! (`Second::Continuity`) and the update phase (`rules::tick::update`) projects it, finishes the
//! walk and counts the replan (`after_continuity`), in that order.

use std::sync::Arc;

use indexmap::IndexMap;

use crate::config::movement::Movement;
use crate::entities::{Activity, RequestStatus};
use crate::error::{Error, Result};
use crate::events::writer::WriteResult;
use crate::events::{EventKind, EventRow, EventStatus};
use crate::geometry::Pt;
use crate::rules::care_receipts::{continuity_record, Continuity};
use crate::rules::kit::movement::KEY as MOVEMENT;
use crate::rules::kit::{self, add_metric, log_record, set_agent, Events, Held, Kept};
use crate::rules::movement;
use crate::rules::overlay::{self, Beds};
use crate::rules::population_lifecycle::{self, Rewalk};
use crate::rules::travel::{self, approach_route, plan_travel, write_travel, Route, Routing, Trip, Walking};
use crate::run::services::Manager;
use crate::state::movement::{Journey, MovementRow};
use crate::value::V;
use crate::world::World;

const REPLAN: &str = "movement_replan_count";
const BLOCKED: &str = "movement_replan_blocked_count";
const STAFF_SUPPORT_SOURCE: &str = "ASM-STAFF-SUPPORT-LIFECYCLE-V1";

fn refuse<T>(reason: &'static str) -> Result<T> {
    Err(Error::unsupported(reason))
}

/// The refusal of an overlay namespace the world holds another value of (lane P9-1a: the host's
/// `Holding` answers it).
pub const OTHER_OVERLAY: &str = "the world holds another overlay state";

/// What a replan reads beside the world.
pub struct Replanning<'a> {
    pub routing: Routing<'a>,
    pub walking: Walking<'a>,
    /// What the bed's plan (`overlay::plan_bed`) reads, and whether the world holds
    /// `geometry_overlay_v1`, whose bed a sleeper lets go.
    pub beds: Beds<'a>,
    /// The movement section of the configs, for the walk in a room.
    pub movement: &'a Kept<Movement>,
    /// `controller.staff_service`, for a support's policy version and cooldown.
    pub staff_service: &'a Manager,
    /// Whether the world holds `population_lifecycle_v1`, whose pending relocation follows the
    /// walk of a relocation.
    pub lifecycle: &'a Held,
}

/// The person's journey, where they have one and are a person of the world: else nothing to replan.
pub fn journey_of(world: &World, agent_id: &str) -> Result<Option<Journey>> {
    let journey = world.row::<MovementRow>(MOVEMENT)?.journeys.get(agent_id).cloned();
    let known = world.rows()?.agents.contains_key(agent_id);
    Ok(journey.filter(|_| known))
}

/// What the old trip's stop leaves: the event suppressed, the task gone, the person idle where
/// their position says, and no journey. Says Unsupported only before its first write. Returns the
/// serials of the queue's slots it took out.
pub fn stop(world: &World, agent_id: &Arc<str>, journey: &Journey, minute: i64) -> WriteResult<Vec<u64>> {
    let events = Events::of(world)?;
    let old = {
        let queue = world.queue()?;
        match queue.serial_of(&journey.event_id) {
            None => None,
            Some(serial) => match &queue.slot(serial).row {
                Some(row) => Some(row.clone()),
                None => return Err(Error::unsupported("the trip's event has no row").into()),
            },
        }
    };
    let zone = world.row::<MovementRow>(MOVEMENT)?.positions.get(&**agent_id).map(|position| position.zone_id.clone());
    if !world.rows()?.agents.contains_key(&**agent_id) {
        return Err(Error::unsupported("a row has no object").into());
    }

    // Write.
    let mut taken = Vec::new();
    if let Some(old) = old {
        taken.extend(events.settle(&old, minute, EventStatus::Suppressed, Some("the route changed before travel completion"))?.taken);
    }
    {
        let mut rows = world.rows_mut()?;
        rows.active_tasks.remove_row(&journey.task_id);
        if let Some(zone) = zone {
            if let Some(row) = rows.agents.get_mut(&**agent_id) {
                row.zone_id = zone;
            }
        }
        set_agent(&mut rows, agent_id, Activity::Idle, None)?;
    }
    movement::stop_journey(world, agent_id)?;
    Ok(taken)
}

/// What the second step leaves for the update phase.
pub enum Second {
    /// Done: the serials of the queue's slots it took out.
    Done(Vec<u64>),
    /// A support whose staff the person can no longer reach: its continuity receipt, recorded
    /// APPLIED at `minute`, is to be projected (`care_receipts::ingest_applied`), and then
    /// `after_continuity` finishes the person's walk.
    Continuity { event: EventRow, minute: i64, taken: Vec<u64> },
}

/// The second step: a new route from where the stop left them. Says Unsupported only before its
/// first write.
pub fn second_step(world: &World, replanning: &Replanning<'_>, agent_id: &Arc<str>, journey: &Journey, minute: i64) -> WriteResult<Second> {
    let step = Step { world, replanning, minute };
    match &*journey.purpose {
        "staff_support_travel" => match step.staff_support(agent_id, journey)? {
            // A support kept is no replan blocked.
            Support::Kept(taken) => {
                add_metric(world, REPLAN)?;
                Ok(Second::Done(taken))
            }
            Support::Lost { event, minute, taken } => Ok(Second::Continuity { event, minute, taken }),
        },
        "sleep_bed" => step.sleep_bed(agent_id, journey).map(|()| Second::Done(Vec::new())),
        "presence_relocation" => step.relocation(agent_id, journey).map(|()| Second::Done(Vec::new())),
        _ => step.walk(agent_id, journey).map(|()| Second::Done(Vec::new())),
    }
}

/// After the continuity receipt of `Second::Continuity` and the end of the walk: the replan, which
/// kept no support, counted.
pub fn after_continuity(world: &World) -> Result<()> {
    add_metric(world, BLOCKED)?;
    add_metric(world, REPLAN)
}

enum Support {
    /// The support goes on, rescheduled: the serials of the queue's slots taken out.
    Kept(Vec<u64>),
    /// The staff's route is unavailable: the continuity receipt, written to the log.
    Lost { event: EventRow, minute: i64, taken: Vec<u64> },
}

struct Step<'a, 'r> {
    world: &'a World,
    replanning: &'a Replanning<'r>,
    minute: i64,
}

impl Step<'_, '_> {
    fn zone_of(&self, agent_id: &str) -> Result<Arc<str>> {
        match self.world.rows()?.agents.get(agent_id) {
            Some(agent) => Ok(agent.zone_id.clone()),
            None => refuse("no such agent"),
        }
    }

    fn travel(&self, events: &Events<'_>, agent_id: &Arc<str>, route: Route, points: Vec<Pt>, journey: &Journey) -> Result<Option<travel::PlannedTrip>> {
        plan_travel(
            self.world,
            events,
            self.replanning.walking,
            Trip {
                agent_id: agent_id.clone(),
                route,
                points,
                purpose: &journey.purpose,
                facility_id: journey.facility_id.clone(),
                minute: self.minute,
                causation_id: Some(journey.event_id.clone()),
                support_request_id: None,
                support_staff_id: None,
            },
        )
    }

    fn sleep_bed(&self, agent_id: &Arc<str>, journey: &Journey) -> WriteResult<()> {
        let world = self.world;
        let zone = self.zone_of(agent_id)?;
        let events = Events::of(world)?;
        let bed = overlay::plan_bed(world, &self.replanning.beds, agent_id)?;
        let trip = match &bed {
            Some(bed) if bed.travel_minutes > 0 => {
                let route = Route {
                    origin: zone.clone(),
                    destination: zone.clone(),
                    zone_ids: vec![zone.clone(), zone.clone()],
                    edge_ids: Vec::new(),
                    minutes: bed.travel_minutes,
                };
                self.travel(&events, agent_id, route, bed.path.to_vec(), journey)?
            }
            _ => None,
        };
        if let (Some(bed), Some(trip)) = (&bed, trip) {
            overlay::write_bed(world, self.replanning.beds.overlay, agent_id, bed)?;
            write_travel(world, &events, trip)?;
            return Ok(add_metric(world, REPLAN)?);
        }
        match &bed {
            Some(bed) if bed.travel_minutes <= 0 => {
                overlay::write_bed(world, self.replanning.beds.overlay, agent_id, bed)?;
                // The person is at their bed: their position says so, where the world has positions.
                if matches!(self.replanning.walking.movement, Held::Held) {
                    movement::place_at_point(world, agent_id, &zone, bed.point)?;
                }
            }
            _ => {
                add_metric(world, BLOCKED)?;
                overlay::release(world, self.replanning.beds.overlay, "bed_reservations", Some(agent_id))?;
            }
        }
        set_agent(&mut *world.rows_mut()?, agent_id, Activity::Sleeping, None)?;
        Ok(add_metric(world, REPLAN)?)
    }

    fn walk(&self, agent_id: &Arc<str>, journey: &Journey) -> WriteResult<()> {
        let world = self.world;
        let zone = self.zone_of(agent_id)?;
        let facility = {
            let rows = world.rows()?;
            journey.facility_id.as_ref().and_then(|id| rows.facilities.get(id).map(|facility| (id.clone(), facility.zone_id.clone())))
        };
        let mut target = journey.destination_zone_id.clone();
        if let Some((facility_id, facility_zone)) = facility {
            target = facility_zone;
            if zone == target {
                return self.within_the_room(agent_id, journey, &facility_id, &zone);
            }
        }
        let route = travel::route(world, &self.replanning.routing, &zone, &target, agent_id)?.filter(|route| !route.edge_ids.is_empty());
        match route {
            Some(route) => {
                // The trip planned and written (`travel::write_travel`); whether it was, no one
                // reads here.
                let events = Events::of(world)?;
                if let Some(trip) = self.travel(&events, agent_id, route, Vec::new(), journey)? {
                    write_travel(world, &events, trip)?;
                }
            }
            None => add_metric(world, BLOCKED)?,
        }
        Ok(add_metric(world, REPLAN)?)
    }

    /// A relocation's walk (`population_lifecycle::write_relocation`): the walk again to the zone
    /// the person moves to, and the pending relocation follows it (#639). It names the new walk's
    /// task and arrival; with no walk from here (no route, or none that can be scheduled) it is
    /// dropped, as a sleeper's bed is let go, and the person stays where the stop left them.
    fn relocation(&self, agent_id: &Arc<str>, journey: &Journey) -> WriteResult<()> {
        let world = self.world;
        // A walk no pending relocation names is any other walk.
        let Some(origin) = population_lifecycle::relocation_origin(world, self.replanning.lifecycle, agent_id)? else {
            return self.walk(agent_id, journey);
        };
        let zone = self.zone_of(agent_id)?;
        let route = travel::route(world, &self.replanning.routing, &zone, &journey.destination_zone_id, agent_id)?.filter(|route| !route.edge_ids.is_empty());
        let mut walk = None;
        match route {
            Some(route) => {
                let events = Events::of(world)?;
                if let Some(trip) = self.travel(&events, agent_id, route, Vec::new(), journey)? {
                    // The arrival names the zone the relocation left, which its completion reads.
                    let trip = trip.from_origin(&origin);
                    walk = Some(Rewalk { task_id: trip.task_id().clone(), event_id: trip.event().event_id.clone(), due_minute: trip.event().due_minute });
                    write_travel(world, &events, trip)?;
                }
            }
            None => add_metric(world, BLOCKED)?,
        }
        population_lifecycle::follow_replan(world, agent_id, walk)?;
        Ok(add_metric(world, REPLAN)?)
    }

    fn within_the_room(&self, agent_id: &Arc<str>, journey: &Journey, facility_id: &str, zone: &Arc<str>) -> WriteResult<()> {
        let world = self.world;
        let found = approach_route(world, self.replanning.walking, self.replanning.movement, agent_id, facility_id)?.filter(|(_, points)| !points.is_empty());
        match found {
            Some((route, points)) if route.minutes > 0 && points.len() > 1 => {
                let events = Events::of(world)?;
                if let Some(trip) = self.travel(&events, agent_id, route, points, journey)? {
                    write_travel(world, &events, trip)?;
                }
            }
            Some((_, points)) => movement::place_in_room(world, agent_id, zone, points[points.len() - 1])?,
            None => add_metric(world, BLOCKED)?,
        }
        Ok(add_metric(world, REPLAN)?)
    }

    /// The new trip to a staff member's support: whether the person still has their support.
    fn staff_support(&self, agent_id: &Arc<str>, journey: &Journey) -> WriteResult<Support> {
        let world = self.world;
        let minute = self.minute;
        // The texts a Run's error keeps.
        let lost = || Error::value_error("replanned resident trip lost its assigned support task");
        let Some(request_id) = journey.support_request_id.clone() else {
            return Err(lost().into());
        };
        let found = assigned_support(world, &request_id)?;
        let events = Events::of(world)?;
        // The completion of this task, which must be one and due with it.
        let mut completions = completions_of(world, &found.task_id)?;
        if completions.len() != 1 || completions[0].due_minute != found.due {
            return Err(Error::value_error("replanned resident trip has inconsistent support completion").into());
        }
        let previous = completions.remove(0);
        let service_minutes = found.due - found.start;
        let zone = self.zone_of(agent_id)?;
        let route = travel::route(world, &self.replanning.routing, &zone, &found.staff_zone, agent_id)?;
        let route_minutes = route.as_ref().map_or(0, |route| route.minutes);
        let Some(due) = minute.checked_add(route_minutes).and_then(|at| at.checked_add(service_minutes)) else {
            return Err(Error::unsupported("a due minute out of range").into());
        };
        let mut can_schedule = route.is_some() && due < events.duration();
        let mut trip = None;
        if let Some(route) = route.filter(|route| can_schedule && route.minutes > 0) {
            trip = plan_travel(
                world,
                &events,
                self.replanning.walking,
                Trip {
                    agent_id: agent_id.clone(),
                    route,
                    points: Vec::new(),
                    purpose: "staff_support_travel",
                    facility_id: None,
                    minute,
                    causation_id: Some(journey.event_id.clone()),
                    support_request_id: Some(request_id.clone()),
                    support_staff_id: Some(found.staff_id.clone()),
                },
            )?;
            can_schedule = trip.is_some();
        }
        let service = kit::policy(self.replanning.staff_service.object())?;
        let mut taken = Vec::new();
        if can_schedule {
            let sequence = events.next_sequence()? + i64::from(trip.is_some());
            let policy = kit::exact_str(kit::policy(service.value("policy_version"))?)?;
            let event = reschedule_event(
                SupportIds { request_id: &request_id, agent_id, staff_id: &found.staff_id, task_id: &found.task_id },
                service_minutes,
                due,
                sequence,
                journey,
                policy,
            )?;
            // Write.
            match trip {
                Some(trip) => write_travel(world, &events, trip)?,
                None => set_agent(&mut *world.rows_mut()?, agent_id, Activity::SeekingHelp, None)?,
            }
            taken.extend(events.settle(&previous, minute, EventStatus::Suppressed, Some("support completion was rescheduled after a route change"))?.taken);
            events.allocate_sequence()?;
            {
                let mut rows = world.rows_mut()?;
                if let Some(task) = rows.active_tasks.get_mut(&found.task_id) {
                    task.start_minute = minute + route_minutes;
                    task.due_minute = due;
                }
                if let Some(staff) = rows.staff.get_mut(&found.staff_id) {
                    staff.busy_until = due;
                }
            }
            events.schedule(event)?;
            return Ok(Support::Kept(taken));
        }
        let cooldown = kit::exact_int(kit::policy(service.value("cooldown_minutes"))?)?;
        let Some(until) = minute.checked_add(cooldown) else {
            return Err(Error::unsupported("a minute out of range").into());
        };
        // Write.
        taken.extend(
            events.settle(&previous, minute, EventStatus::Suppressed, Some("support completion was cancelled because the staff route is unavailable"))?.taken,
        );
        let unresolved = found.timeout <= minute;
        write_support_dropped(world, &found, &request_id, agent_id, unresolved, (minute, until))?;
        if unresolved {
            add_metric(world, "support_unresolved_count")?;
        }
        let made = continuity_record(
            world,
            Continuity {
                request_id: &request_id,
                agent_id,
                task_id: &found.task_id,
                previous_staff: &found.staff_id,
                status: if unresolved { "unresolved" } else { "requeued" },
            },
            &journey.event_id,
            "route_unreachable",
        )?;
        log_record(world, &made.event, made.minute, EventStatus::Applied, Some(&made.detail))?;
        Ok(Support::Lost { event: made.event, minute: made.minute, taken })
    }
}

/// The assigned support of a replanned trip: its staff member and their zone, its task with its
/// start and due minute, and the request's timeout.
struct Found {
    staff_id: Arc<str>,
    staff_zone: Arc<str>,
    task_id: Arc<str>,
    start: i64,
    due: i64,
    timeout: i64,
}

/// The support a replanned trip is to, as its request assigns it; a ValueError for a support lost.
fn assigned_support(world: &World, request_id: &Arc<str>) -> Result<Found> {
    let lost = || Error::value_error("replanned resident trip lost its assigned support task");
    let rows = world.rows()?;
    let Some(request) = rows.support_requests.get(&request_id) else {
        return Err(lost().into());
    };
    let (Some(staff_id), Some(task_id)) = (&request.assigned_staff_id, &request.task_id) else {
        return Err(lost().into());
    };
    let (Some(staff), Some(task)) = (rows.staff.get(staff_id), rows.active_tasks.get(task_id)) else {
        return Err(lost().into());
    };
    if request.status != RequestStatus::Assigned || &*task.kind != "staff_support" {
        return Err(lost().into());
    }
    Ok(Found {
        staff_id: staff_id.clone(),
        staff_zone: staff.zone_id.clone(),
        task_id: task_id.clone(),
        start: task.start_minute,
        due: task.due_minute,
        timeout: request.timeout_minute,
    })
}

/// The pending completions of the task, in the queue's order.
fn completions_of(world: &World, task_id: &Arc<str>) -> Result<Vec<Arc<EventRow>>> {
    let mut completions = Vec::new();
    let queue = world.queue()?;
    for (_, serial) in queue.ordered() {
        let Some(row) = &queue.slot(*serial).row else {
            return Err(Error::unsupported("a pending event has no row").into());
        };
        let V::Map(payload) = &row.payload else {
            continue;
        };
        let names_it = matches!(payload.get("task_id"), Some(V::Str(task)) if **task == **task_id);
        if &*row.event_type == "staff_support_complete" && names_it {
            completions.push(row.clone());
        }
    }
    Ok(completions)
}

/// The support called off: its task gone, its staff member free, its request back to pending (or
/// unresolved, until `until`) and its person seeking help again (or idle in the cooldown).
fn write_support_dropped(
    world: &World,
    found: &Found,
    request_id: &Arc<str>,
    agent_id: &Arc<str>,
    unresolved: bool,
    (minute, until): (i64, i64),
) -> Result<()> {
    let mut rows = world.rows_mut()?;
    rows.active_tasks.remove_row(&found.task_id);
    if let Some(staff) = rows.staff.get_mut(&found.staff_id) {
        staff.work_queue.clear();
        staff.active_task_id = None;
        staff.busy_until = 0;
    }
    if let Some(request) = rows.support_requests.get_mut(&request_id) {
        request.assigned_staff_id = None;
        request.task_id = None;
        if unresolved {
            request.status = RequestStatus::Unresolved;
            request.resolved_minute = Some(minute);
            request.cooldown_until = until;
        } else {
            request.status = RequestStatus::Pending;
        }
    }
    if let Some(agent) = rows.agents.get_mut(&**agent_id) {
        agent.target_id = None;
        if unresolved {
            agent.activity = Activity::Idle;
            agent.support_request_id = None;
            agent.support_cooldown_until = until;
        } else {
            agent.activity = Activity::SeekingHelp;
            agent.support_request_id = Some(request_id.clone());
        }
    }
    Ok(())
}

/// The IDs of a staff support: its request, its person, its staff member and its task.
#[derive(Clone, Copy)]
struct SupportIds<'a> {
    request_id: &'a Arc<str>,
    agent_id: &'a Arc<str>,
    staff_id: &'a Arc<str>,
    task_id: &'a Arc<str>,
}

/// The new `staff_support_complete` of a support whose route changed.
fn reschedule_event(support: SupportIds<'_>, service_minutes: i64, due: i64, sequence: i64, journey: &Journey, policy: &Arc<str>) -> Result<EventRow> {
    let SupportIds { request_id, agent_id, staff_id, task_id } = support;
    let mut payload: IndexMap<Arc<str>, V> = IndexMap::with_capacity(5);
    payload.insert(Arc::from("request_id"), V::Str(request_id.clone()));
    payload.insert(Arc::from("agent_id"), V::Str(agent_id.clone()));
    payload.insert(Arc::from("staff_id"), V::Str(staff_id.clone()));
    payload.insert(Arc::from("task_id"), V::Str(task_id.clone()));
    payload.insert(Arc::from("support_duration_minutes"), V::Int(service_minutes));
    let mut provenance: IndexMap<Arc<str>, V> = IndexMap::with_capacity(4);
    provenance.insert(Arc::from("source_type"), V::Str(Arc::from("assumption")));
    provenance.insert(Arc::from("source_id"), V::Str(Arc::from(STAFF_SUPPORT_SOURCE)));
    provenance.insert(Arc::from("policy_version"), V::Str(policy.clone()));
    provenance.insert(Arc::from("rescheduled_after_route_change"), V::Bool(true));
    EventRow {
        event_id: Arc::from(format!("staff-support-complete-{sequence}")),
        kind: EventKind::Completion,
        due_minute: due,
        priority: 0,
        sequence,
        event_type: Arc::from("staff_support_complete"),
        payload: V::Map(payload),
        source_id: Some(task_id.clone()),
        causation_id: Some(journey.event_id.clone()),
        provenance: V::Map(provenance),
    }
    .checked()
    .ok_or_else(|| Error::unsupported("the event's values are not what an event takes"))
}
