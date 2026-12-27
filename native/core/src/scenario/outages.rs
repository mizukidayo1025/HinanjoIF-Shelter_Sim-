//! Operator-selected service interruptions for the generated shelter.
use std::collections::BTreeSet;

use serde::Deserialize;

use crate::contracts;
use crate::host::Contract;
use crate::scenario::facility::Facility;
use crate::scenario::profiles::{map, text};
use crate::scenario::request::{Refusal, OPERATOR_CONDITION_SOURCE_ID};
use crate::value::V;

const INFRASTRUCTURE_SOURCE: &str = "ASM-A03-INFRASTRUCTURE-V1";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Kind {
    FacilityOutage,
    WaterOutage,
    PowerOutage,
    ZoneClosure,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Outage {
    kind: Kind,
    facility_id: Option<String>,
    zone_id: Option<String>,
    start_minute: i64,
    end_minute: i64,
    units_out: Option<i64>,
}

impl Outage {
    fn kind(&self) -> &'static str {
        match self.kind {
            Kind::FacilityOutage => "facility_outage",
            Kind::WaterOutage => "water_outage",
            Kind::PowerOutage => "power_outage",
            Kind::ZoneClosure => "zone_closure",
        }
    }

    pub(crate) fn dump(&self) -> V {
        let mut fields = vec![("kind", text(self.kind())), ("start_minute", V::Int(self.start_minute)), ("end_minute", V::Int(self.end_minute))];
        if let Some(id) = &self.facility_id {
            fields.push(("facility_id", text(id)));
        }
        if let Some(id) = &self.zone_id {
            fields.push(("zone_id", text(id)));
        }
        if let Some(units) = self.units_out {
            fields.push(("units_out", V::Int(units)));
        }
        map(fields)
    }
}

pub(crate) fn read_outages(value: &V) -> Result<Vec<Outage>, Refusal> {
    let V::List(items) = value else { return Err(Refusal::Invalid("operational_conditions.scheduled must be a list".into())) };
    if items.len() > 32 {
        return Err(Refusal::Invalid("設備の停止条件は32件以内にしてください。".into()));
    }
    items
        .iter()
        .map(|item| {
            let V::Map(fields) = item else { return Err(Refusal::Invalid("停止条件はオブジェクトで指定してください。".into())) };
            if !matches!(fields.get("kind"), Some(V::Str(kind)) if matches!(kind.as_ref(), "facility_outage" | "water_outage" | "power_outage" | "zone_closure")) {
                return Err(Refusal::Unsupported("operational_conditions.scheduled".into()));
            }
            let raw = item.to_json().map_err(|error| Refusal::Invalid(error.to_string()))?;
            let outage: Outage = serde_json::from_slice(&raw).map_err(|_| Refusal::Invalid("停止条件の設備と時刻を確認してください。".into()))?;
            if outage.start_minute < 0
                || outage.end_minute <= outage.start_minute
                || (outage.kind == Kind::ZoneClosure) != outage.zone_id.is_some()
                || (outage.kind != Kind::ZoneClosure) != outage.facility_id.is_some()
                || outage.facility_id.iter().chain(&outage.zone_id).any(|id| id.is_empty() || id.len() > 64)
                || (outage.kind == Kind::FacilityOutage) != outage.units_out.is_some()
                || outage.units_out.is_some_and(|units| !(1..=1000).contains(&units))
            {
                return Err(Refusal::Invalid("停止条件の設備、停止数、開始・復旧時刻を確認してください。".into()));
            }
            Ok(outage)
        })
        .collect()
}

pub(crate) fn append_outages(
    outages: &[Outage],
    compiled: &mut super::conditions::Compiled,
    duration: i64,
    facilities: &[Facility],
    edges: &[super::facility::ZoneEdge],
) -> Result<(), Refusal> {
    let mut closures = Vec::new();
    let mut equipment = Vec::new();
    let mut route_count = 0;
    for (input_index, outage) in outages.iter().enumerate() {
        let Some(zone) = &outage.zone_id else {
            equipment.push((input_index, outage.clone()));
            continue;
        };
        let entries = edges.iter().filter(|edge| edge.to_zone_id == *zone && edge.from_zone_id != *zone).count();
        if matches!(zone.as_str(), "intake" | "corridor") || entries == 0 || outage.end_minute >= duration {
            compiled.blockers.push(format!("区画 {zone} の入場制限または解除時刻を確認してください。"));
            continue;
        }
        route_count += entries;
        closures.push(outage.dump());
        equipment.extend(facilities.iter().filter(|item| item.zone_id == *zone).filter_map(|item| {
            let units = item.working_units.unwrap_or(item.capacity);
            (units > 0).then(|| {
                (
                    input_index,
                    Outage {
                        kind: Kind::FacilityOutage,
                        facility_id: Some(item.id.clone()),
                        zone_id: None,
                        start_minute: outage.start_minute,
                        end_minute: outage.end_minute,
                        units_out: Some(units),
                    },
                )
            })
        }));
    }
    if !closures.is_empty() {
        compiled.model_configs.push(("initial_zone_closures".into(), map(vec![("closures", V::List(closures))])));
    }
    if route_count > crate::program::MAX_EFFECTS {
        compiled.blockers.push("区画への通行制限は50件以内にしてください。".into());
    }
    if equipment.len() * 2 + compiled.scheduled_events.len() > 128 {
        compiled.blockers.push("区画の設備を含む停止イベントを128件以内にしてください。".into());
        return Ok(());
    }
    let mut accepted: Vec<&Outage> = Vec::new();
    let mut electric = BTreeSet::new();
    let resource_service = compiled.model_configs.iter().any(|(key, _)| key == "resource_service");
    for (index, (input_index, outage)) in equipment.iter().enumerate() {
        let id = outage.facility_id.as_deref().expect("equipment target");
        let Some(facility) = facilities.iter().find(|facility| facility.id == id) else {
            compiled.blockers.push(format!("停止対象の設備 {id} を確認できません。"));
            continue;
        };
        if outage.end_minute >= duration {
            compiled.blockers.push("設備の復旧時刻はシミュレーション終了前にしてください。".into());
            continue;
        }
        if accepted
            .iter()
            .any(|other| other.facility_id == outage.facility_id && other.start_minute <= outage.end_minute && outage.start_minute <= other.end_minute)
        {
            compiled.blockers.push(format!("設備 {id} の停止条件には重ならない時間を指定してください。"));
            continue;
        }
        let target = || text(&facility.id);
        let facility_id = || ("facility_id", target());
        let outage_id = format!("operator-outage-{index:03}");
        let event_id = |kind: &str| format!("operator-outage-{index:03}-{kind}");
        let start_id = event_id(outage.kind());
        let mut event = |kind: &str, minute, payload, cause| {
            let sequence = compiled.scheduled_events.len() as i64 + 1;
            compiled.scheduled_events.push(map(vec![
                ("id", text(&event_id(kind))),
                ("kind", text("exogenous")),
                ("due_minute", V::Int(minute)),
                ("priority", V::Int(0)),
                ("sequence", V::Int(sequence)),
                ("event_type", text(kind)),
                ("payload", payload),
                ("source_id", text(OPERATOR_CONDITION_SOURCE_ID)),
                ("causation_id", cause),
                (
                    "provenance",
                    map(vec![
                        ("input_path", text(&format!("operational_conditions.scheduled[{input_index}]"))),
                        ("source_type", text("operator")),
                        ("units", text("simulation_minutes")),
                    ]),
                ),
            ]));
        };
        match outage.kind {
            Kind::FacilityOutage => {
                let units = outage.units_out.expect("validated outage");
                if units > facility.working_units.unwrap_or(facility.capacity) {
                    compiled.blockers.push(format!("設備 {} の停止数が稼働数を超えています。", facility.id));
                    continue;
                }
                event("facility_outage", outage.start_minute, map(vec![facility_id(), ("units_out", V::Int(units))]), V::Null);
                event("facility_recovery", outage.end_minute, map(vec![facility_id(), ("units_restored", V::Int(units))]), text(&start_id));
            }
            Kind::WaterOutage => {
                if facility.kind != "water_station" || !resource_service {
                    compiled.blockers.push("断水には給水設備と水・食料の初期在庫が必要です。".into());
                    continue;
                }
                let identifier = ("outage_id", text(&outage_id));
                event("water_outage", outage.start_minute, map(vec![identifier.clone(), facility_id()]), V::Null);
                event("water_restored", outage.end_minute, map(vec![identifier]), text(&start_id));
            }
            Kind::PowerOutage => {
                // The operator explicitly picked the single facility dependent on this supply.
                let component = format!("operator-power-{}", facility.id);
                electric.insert((facility.id.clone(), component.clone()));
                event(
                    "power_outage",
                    outage.start_minute,
                    map(vec![("outage_id", text(&outage_id)), ("component_id", text(&component)), ("until_minute", V::Int(outage.end_minute))]),
                    V::Null,
                );
            }
            Kind::ZoneClosure => unreachable!("zone closures expanded to equipment"),
        }
        accepted.push(outage);
    }
    if !electric.is_empty() {
        let edges = electric.iter().map(|(facility, component)| map(vec![("dependent_id", text(facility)), ("dependency_id", text(component))])).collect();
        let raw = map(vec![("source_id", text(INFRASTRUCTURE_SOURCE)), ("dependency_edges", V::List(edges))]);
        let canonical = contracts::validate(&Contract::Infrastructure, &raw).map_err(|error| Refusal::Invalid(error.to_string()))?;
        compiled.model_configs.push(("infrastructure".into(), canonical));
    }
    Ok(())
}
