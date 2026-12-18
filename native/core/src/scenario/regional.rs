//! Simulation inputs from a versioned regional dataset supplied by the browser host.
use std::collections::BTreeMap;

use serde::Deserialize;
use serde_json::Value;

use super::population::{AgeBand, HouseholdSizeMix, PopulationInput};

#[derive(Default, Deserialize)]
pub(crate) struct RegionalInputs {
    schema_version: u32,
    #[serde(default)]
    age_bands: Vec<PublishedAgeBand>,
    household_mix: Option<PublishedHouseholdMix>,
    pub(crate) selected_shelter_id: Option<String>,
    #[serde(default)]
    facility_values: BTreeMap<String, PublishedFacility>,
}

#[derive(Deserialize)]
struct PublishedAgeBand {
    label: String,
    age_min: i64,
    age_max: i64,
    population_count: i64,
    source_ids: Vec<String>,
}

#[derive(Deserialize)]
struct PublishedHouseholdMix {
    size_weights: BTreeMap<i64, f64>,
    source_ids: Vec<String>,
}

#[derive(Deserialize)]
pub(crate) struct PublishedFacility {
    pub(crate) source_id: String,
    #[serde(default)]
    pub(crate) value_sources: BTreeMap<String, String>,
    pub(crate) capacity: Option<i64>,
    pub(crate) gross_area_m2: Option<f64>,
    pub(crate) usable_sleeping_area_m2: Option<f64>,
    pub(crate) accessible_toilet_count: Option<i64>,
    pub(crate) water_station_count: Option<i64>,
    pub(crate) water_ml: Option<i64>,
    pub(crate) food_meal_units: Option<i64>,
}

impl RegionalInputs {
    pub(crate) fn read(research: &Value) -> Result<Self, String> {
        let Some(regional) = research.get("open_data") else { return Ok(Self::default()) };
        let inputs: Self = serde_json::from_value(regional.clone()).map_err(|_| "invalid regional inputs".to_owned())?;
        let sources = research.get("sources").and_then(Value::as_array).ok_or("missing regional sources")?;
        let known = |id: &str| {
            !id.is_empty()
                && id.len() <= 64
                && sources.iter().any(|record| {
                    record.get("id").and_then(Value::as_str) == Some(id)
                        && matches!(record.get("source_kind").and_then(Value::as_str), Some("official" | "municipal"))
                })
        };
        let sourced = |ids: &[String]| !ids.is_empty() && ids.iter().all(|id| known(id));
        if inputs.schema_version != 1 || inputs.age_bands.len() > 121 || inputs.facility_values.len() > 500 {
            return Err("unsupported regional inputs version or size".into());
        }
        if inputs.age_bands.iter().any(|band| {
            band.label.is_empty()
                || band.label.len() > 480
                || !(0..=120).contains(&band.age_max)
                || !(0..=band.age_max).contains(&band.age_min)
                || !(0..=1_000_000_000).contains(&band.population_count)
                || !sourced(&band.source_ids)
        }) {
            return Err("invalid or unsourced regional age bands".into());
        }
        if inputs.household_mix.as_ref().is_some_and(|mix| {
            mix.size_weights.is_empty()
                || !sourced(&mix.source_ids)
                || mix.size_weights.iter().any(|(size, weight)| !(1..=10).contains(size) || !(0.0..=1e9).contains(weight))
                || !mix.size_weights.values().any(|weight| *weight > 0.0)
        }) {
            return Err("invalid or unsourced regional household distribution".into());
        }
        if let Some(id) = &inputs.selected_shelter_id {
            let matching = research.get("shelters").and_then(Value::as_array).is_some_and(|shelters| {
                shelters.iter().any(|shelter| {
                    shelter.get("id").and_then(Value::as_str) == Some(id.as_str())
                        && shelter.get("designation_type").and_then(Value::as_str) == Some("designated_shelter")
                        && shelter.get("source_id").and_then(Value::as_str).is_some_and(known)
                })
            });
            if !matching {
                return Err("selected designated shelter is absent from sourced research".into());
            }
        }
        if let Some(facility) = inputs.facility() {
            if !known(&facility.source_id)
                || facility.value_sources.values().any(|id| !known(id))
                || facility.water_station_count.is_some_and(|n| !(1..=100).contains(&n))
                || facility.capacity.is_some_and(|n| !(1..=100_000).contains(&n))
                || [facility.gross_area_m2, facility.usable_sleeping_area_m2].into_iter().flatten().any(|n| !(n > 0.0 && n <= 100_000.0))
                || facility.accessible_toilet_count.is_some_and(|n| !(0..=20).contains(&n))
                || [facility.water_ml, facility.food_meal_units].into_iter().flatten().any(|n| !(0..=1_000_000_000).contains(&n))
            {
                return Err("invalid or unsourced published facility values".into());
            }
        }
        Ok(inputs)
    }

    pub(crate) fn facility(&self) -> Option<&PublishedFacility> {
        self.facility_values.get(self.selected_shelter_id.as_ref()?)
    }

    pub(crate) fn apply_population(&self, input: &mut PopulationInput) {
        input.age_bands = self
            .age_bands
            .iter()
            .map(|band| AgeBand {
                label: band.label.clone(),
                age_min: band.age_min,
                age_max: band.age_max,
                population_count: band.population_count,
                source_ids: band.source_ids.clone(),
            })
            .collect();
        input.household_mix = self.household_mix.as_ref().map(|mix| HouseholdSizeMix {
            size_weights: mix.size_weights.iter().map(|(&size, &weight)| (size, weight)).collect(),
            source_ids: mix.source_ids.clone(),
        });
    }
}


impl PublishedFacility {
    pub(crate) fn source_for(&self, key: &str) -> &str {
        self.value_sources.get(key).unwrap_or(&self.source_id)
    }
}
