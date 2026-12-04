"""ScenarioSpec loading, canonical JSON, schema versions and the inputs it refuses."""

from __future__ import annotations

import json
from pathlib import Path

import pytest
from pydantic import ValidationError
from support.paths import SCENARIO_100_AGENTS

from sheltersim.experiments.scenario import ScenarioSpec


def test_100_agent_scenario_loads_and_saves_canonical_json(tmp_path: Path) -> None:
    scenario = ScenarioSpec.load(SCENARIO_100_AGENTS)
    saved = tmp_path / "scenario.json"

    scenario.save(saved)
    reloaded = ScenarioSpec.load(saved)

    assert len(scenario.profiles) == 100
    assert len({profile.id for profile in scenario.profiles}) == 100
    assert reloaded.canonical_json() == scenario.canonical_json()
    assert saved.read_text(encoding="utf-8") == scenario.canonical_json() + "\n"


def test_scenario_canonical_json_ignores_collection_input_order() -> None:
    document = json.loads(SCENARIO_100_AGENTS.read_text(encoding="utf-8"))
    for key in ("zones", "zone_edges", "facilities", "staff", "profiles", "scheduled_events"):
        document[key].reverse()

    reordered = ScenarioSpec.model_validate(document)

    assert reordered.canonical_json() == ScenarioSpec.load(SCENARIO_100_AGENTS).canonical_json()


def test_scenario_rejects_unknown_zone_references() -> None:
    document = json.loads(SCENARIO_100_AGENTS.read_text(encoding="utf-8"))
    document["profiles"][0]["initial_zone_id"] = "missing-zone"

    with pytest.raises(ValidationError, match="unknown zone"):
        ScenarioSpec.model_validate(document)


def test_scenario_rejects_negative_facility_capacity() -> None:
    document = json.loads(SCENARIO_100_AGENTS.read_text(encoding="utf-8"))
    document["facilities"][0]["capacity"] = -1

    with pytest.raises(ValidationError, match="greater than or equal to 0"):
        ScenarioSpec.model_validate(document)


def test_scenario_rejects_duplicate_profile_ids() -> None:
    document = json.loads(SCENARIO_100_AGENTS.read_text(encoding="utf-8"))
    document["profiles"][1]["id"] = document["profiles"][0]["id"]

    with pytest.raises(ValidationError, match="duplicate IDs in profiles"):
        ScenarioSpec.model_validate(document)


def test_scenario_rejects_need_values_outside_the_normalized_range() -> None:
    document = json.loads(SCENARIO_100_AGENTS.read_text(encoding="utf-8"))
    document["profiles"][0]["initial_needs"]["hunger"] = 1.1

    with pytest.raises(ValidationError, match="less than or equal to 1"):
        ScenarioSpec.model_validate(document)


def test_scenario_json_loader_upgrades_version_one_through_v2_to_v3() -> None:
    document = json.loads(SCENARIO_100_AGENTS.read_text(encoding="utf-8"))
    document["schema_version"] = 1
    for profile in document["profiles"]:
        profile.pop("initial_needs", None)

    upgraded = ScenarioSpec.from_json(json.dumps(document))

    assert upgraded.schema_version == 3
    assert upgraded.profiles[0].initial_needs.toilet_urgency == 0.0
    assert upgraded.profiles[0].initial_needs.hunger == 0.0
    assert upgraded.profiles[0].initial_needs.fatigue == 0.0


@pytest.mark.parametrize("schema_version", [0, 4])
def test_scenario_loader_rejects_unsupported_schema_versions(schema_version: int) -> None:
    document = json.loads(SCENARIO_100_AGENTS.read_text(encoding="utf-8"))
    document["schema_version"] = schema_version

    with pytest.raises(ValidationError, match="schema_version"):
        ScenarioSpec.from_json(json.dumps(document))


def test_scenario_loader_rejects_unversioned_structural_fields() -> None:
    document = json.loads(SCENARIO_100_AGENTS.read_text(encoding="utf-8"))
    document["unexpected_contract_field"] = "must be versioned before acceptance"

    with pytest.raises(ValidationError, match="Extra inputs are not permitted"):
        ScenarioSpec.from_json(json.dumps(document))


def test_scenario_rejects_reused_event_sequence() -> None:
    scenario_json = json.loads(SCENARIO_100_AGENTS.read_text(encoding="utf-8"))
    scenario_json["scheduled_events"] = [
        {
            "id": "planned-1",
            "due_minute": 1,
            "sequence": 0,
            "event_type": "facility_outage",
        },
        {
            "id": "planned-2",
            "due_minute": 2,
            "sequence": 0,
            "event_type": "facility_outage",
        },
    ]

    with pytest.raises(ValidationError, match="duplicate IDs in scheduled event sequences"):
        ScenarioSpec.model_validate(scenario_json)


def _spatial_scenario_without_geometry() -> dict:
    """A recorded Scenario with `spatial_constraints`, its `facility_geometry` removed."""
    from support.initial_corpus import load_corpus

    document = next(
        json.loads(case["scenario"])
        for case in load_corpus()
        if "spatial_constraints" in json.loads(case["scenario"])["model_configs"]
    )
    document["model_configs"].pop("facility_geometry")
    return document


def test_scenario_rejects_spatial_constraints_without_facility_geometry() -> None:
    """spatial_constraints without facility_geometry is a refused input, not a KeyError
    (#716)."""
    with pytest.raises(ValidationError, match="spatial_constraints requires facility_geometry"):
        ScenarioSpec.model_validate(_spatial_scenario_without_geometry())


@pytest.mark.parametrize(
    "sources",
    [
        pytest.param("append_no_id", id="source-without-id"),
        pytest.param(["SRC-X"], id="string-source"),
        pytest.param({"SRC-X": {}}, id="mapping-of-sources"),
    ],
)
def test_population_context_rejects_malformed_provenance_sources(sources: object) -> None:
    """Provenance sources that are not records with an ID are a refused input, not a KeyError
    or TypeError (#717)."""
    from sheltersim.experiments.initial_scenario import (
        InitialScenarioBuilder,
        InitialScenarioRequest,
    )

    scenario = (
        InitialScenarioBuilder()
        .build(
            InitialScenarioRequest(
                municipality="Synthetic municipality", disaster="earthquake", evacuees=6, seed=7
            )
        )
        .scenario
    )
    document = scenario.model_dump(mode="json")
    assert "population_context" in document["model_configs"]
    ScenarioSpec.model_validate(document)
    if sources == "append_no_id":
        document["provenance"]["sources"].append({"title": "no id"})
    else:
        document["provenance"]["sources"] = sources

    with pytest.raises(ValidationError, match="provenance sources must be records with an ID"):
        ScenarioSpec.model_validate(document)


def _heat_scenario(due_minutes: list[int]) -> dict:
    document = json.loads(SCENARIO_100_AGENTS.read_text(encoding="utf-8"))
    document["model_configs"]["infrastructure"] = {}
    document["scheduled_events"] = [
        {
            "id": f"heat-{due}",
            "kind": "exogenous",
            "due_minute": due,
            "priority": 0,
            "sequence": index,
            "event_type": "extreme_heat",
            "payload": {"stressor_id": f"s{due}", "zone_id": "sleeping", "until_minute": 100},
            "source_id": "ASM-TEST",
        }
        for index, due in enumerate(due_minutes)
    ]
    return document


def test_stressor_zone_limit_does_not_depend_on_event_input_order() -> None:
    """17 overlapping extreme_heat events in one zone are refused in any input order (#743).

    The limit counts the stressors in the order the Run starts them, which is also the order of
    the canonical JSON, so a Scenario that passes is one whose canonical form passes again.
    """
    for due_minutes in (list(range(16, -1, -1)), list(range(0, 17))):
        with pytest.raises(ValidationError, match="at most 16 active stressor events"):
            ScenarioSpec.model_validate(_heat_scenario(due_minutes))

    sixteen = ScenarioSpec.model_validate(_heat_scenario(list(range(15, -1, -1))))
    assert (
        ScenarioSpec.from_json(sixteen.canonical_json()).canonical_json()
        == sixteen.canonical_json()
    )
    # One that ends before the next starts leaves room for it.
    ended = _heat_scenario(list(range(16, -1, -1)))
    ended["scheduled_events"][-1]["payload"]["until_minute"] = 16
    assert ScenarioSpec.model_validate(ended).canonical_json()


def test_malformed_stressor_zone_id_is_a_validation_error() -> None:
    """A ValidationError, not a TypeError or AttributeError that escapes the check (#743)."""
    document = _heat_scenario([0])
    document["scheduled_events"][0]["payload"]["zone_id"] = ["sleeping"]

    with pytest.raises(ValidationError, match="invalid environmental targets"):
        ScenarioSpec.model_validate(document)


def test_malformed_reserve_agent_id_is_a_validation_error() -> None:
    """A ValidationError, not a TypeError or AttributeError that escapes the check (#743)."""
    document = json.loads(SCENARIO_100_AGENTS.read_text(encoding="utf-8"))
    document["initial_stock"] = {
        "schema_version": 1,
        "warehouse_id": "warehouse-h05",
        "zone_id": "sleeping",
        "water_ml": 5000,
        "food_meal_units": 10,
        "source_ids": ["ASM-TEST"],
    }
    document["scheduled_events"] = [
        {
            "id": "reserve-1",
            "kind": "exogenous",
            "due_minute": 0,
            "priority": 0,
            "sequence": 0,
            "event_type": "resource_reserve",
            "payload": {
                "warehouse_id": "warehouse-h05",
                "resource_id": "water_ml",
                "reservation_id": "r1",
                "agent_id": ["A001"],
                "quantity": 1,
            },
            "source_id": "ASM-TEST",
        }
    ]

    with pytest.raises(ValidationError, match="references an unknown Agent"):
        ScenarioSpec.model_validate(document)


def test_malformed_correction_reliability_map_is_a_validation_error() -> None:
    """A ValidationError, not a TypeError or AttributeError that escapes the check (#743)."""
    document = json.loads(SCENARIO_100_AGENTS.read_text(encoding="utf-8"))
    document["model_configs"]["information_spread"] = {"correction_source_reliability_by_id": []}

    with pytest.raises(ValidationError, match="correction source reliability"):
        ScenarioSpec.model_validate(document)


def test_malformed_policy_registry_suite_id_is_a_validation_error() -> None:
    """A ValidationError, not a TypeError or AttributeError that escapes the check (#743)."""
    document = json.loads(SCENARIO_100_AGENTS.read_text(encoding="utf-8"))
    document["model_configs"]["policy_registry"] = {"schema_version": 3, "suite_id": []}

    with pytest.raises(ValidationError, match="unsupported or incorrectly versioned model suite"):
        ScenarioSpec.model_validate(document)


@pytest.mark.parametrize(
    ("queues", "message"),
    [
        ({"schema_version": 2}, "facility_queues requires schema_version 1"),
        ({"queue_capacity_by_facility": {"toilet_1": -1}}, "queue capacities must map"),
        ({"queue_capacity_by_facility": {"toilet_1": 1.5}}, "queue capacities must map"),
        ({"queue_capacity_by_facility": []}, "queue capacities must map"),
    ],
)
def test_scenario_refuses_a_queue_config_the_choice_of_a_facility_cannot_read(
    queues: dict, message: str
) -> None:
    """The strict queue model's Scenario is checked too: the choice of a facility reads the
    schema and the capacities whichever queue model runs (#742)."""
    document = json.loads(SCENARIO_100_AGENTS.read_text(encoding="utf-8"))
    document["model_configs"]["facility_queues"] = queues

    with pytest.raises(ValidationError, match=message):
        ScenarioSpec.model_validate(document)


def test_scenario_refuses_a_need_weighted_queue_retry_delay_out_of_range(
    generated_scenario,
) -> None:
    """The Scenario's check runs the queue model's own (#742): before, a retry delay of 0 passed
    and the Run stopped at the minute the queue rules first read it."""
    document = generated_scenario.model_dump(mode="json")
    document["model_configs"].setdefault("facility_queues", {"schema_version": 1})
    document["model_configs"]["facility_queues"]["retry_delay_minutes"] = 0

    with pytest.raises(ValidationError, match="queue retry delay must be between 1 and 1440"):
        ScenarioSpec.model_validate(document)
