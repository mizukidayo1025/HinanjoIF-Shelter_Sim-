"""The generator records which model implementations a new Scenario uses, default
drafts can start without hand-entered households or geometry, and the
parameter overrides a request selects reach the runtime config, provenance and the
Checkpoint signature.

These check the generator itself, so they build drafts directly. That a generated
Scenario's people survive frames and checkpoints is checked in
tests/unit/web/test_frames.py.
"""

from __future__ import annotations

import pytest

from sheltersim.experiments.initial_scenario import (
    InitialScenarioBuilder,
    InitialScenarioRequest,
)
from sheltersim.region.population import (
    OPERATOR_POPULATION_SOURCE_ID,
    SYNTHETIC_HOUSEHOLD_TEMPLATE_ID,
)


def _request(**policies: str) -> InitialScenarioRequest:
    return InitialScenarioRequest(
        municipality="Synthetic municipality",
        disaster="earthquake",
        evacuees=12,
        duration_days=1,
        seed=42,
        **policies,
    )


def test_generated_scenarios_select_the_default_policies() -> None:
    scenario = InitialScenarioBuilder().build(_request()).scenario

    context = scenario.model_configs["population_context"]
    assert len(context["people"]) == 12
    assert all(person["medication_support"] is None for person in context["people"].values())
    registry = scenario.model_configs["policy_registry"]
    assert registry["body_dynamics"] == "body-feedback-complete-v2"
    assert registry["staff_operations"] == "staff-urgency-first-v1"
    assert registry["staff_fatigue"] == "staff-fatigue-linear-v1"
    assert registry["zone_environment"] == "zone-temperature-comfort-band-v1"
    assert registry["zone_rest"] == "zone-rest-multiplicative-v1"
    assert registry["zone_hygiene"] == "zone-hygiene-linear-v1"
    assert registry["zone_privacy"] == "zone-privacy-threshold-v1"


def _override_request(**overrides: object) -> InitialScenarioRequest:
    return InitialScenarioRequest(
        municipality="Synthetic municipality",
        disaster="earthquake",
        evacuees=8,
        duration_days=1,
        seed=7,
        **overrides,
    )


config_override_values = {
    "behavior.temperature": 0.35,
    "body_dynamics.sleep_debt_stress_rate": 0.004,
    "facility_queues.retry_delay_minutes": 7,
    "social_propagation.stress_spread_per_minute": 0.003,
    "information_spread.base_transmission_probability": 0.35,
    "staff_dynamics.max_continuous_work_minutes": 300,
    "zone_environment.temperature_stress_per_degree_minute": 0.0003,
    "body_dynamics.hygiene_support_relief": 0.3,
}


def test_parameter_overrides_reject_unselected_coefficients_and_catalog_bound_violations() -> None:
    with pytest.raises(ValueError, match="finite JSON numbers"):
        _override_request(
            model_parameter_overrides={
                "body_dynamics.sleep_debt_stress_rate": True,
            }
        )

    with pytest.raises(ValueError, match="not consumed by a selected installed formula"):
        InitialScenarioBuilder().build(
            _override_request(
                model_parameter_overrides={
                    "body_dynamics.unregistered_stress_rate": 0.02,
                },
            )
        )

    with pytest.raises(ValueError, match="outside its Model Catalog bounds"):
        InitialScenarioBuilder().build(
            _override_request(
                model_parameter_overrides={
                    "body_dynamics.sleep_debt_stress_rate": 2.0,
                },
            )
        )

    with pytest.raises(ValueError, match="requires an integer value"):
        InitialScenarioBuilder().build(
            _override_request(
                model_parameter_overrides={
                    "staff_dynamics.max_continuous_work_minutes": 300.5,
                },
            )
        )


def test_per_zone_staff_task_thresholds_reject_unknown_zones_and_fields() -> None:
    builder = InitialScenarioBuilder()
    with pytest.raises(ValueError, match="unknown zone IDs"):
        builder.build(
            _override_request(
                model_parameter_overrides={
                    "staff_operations.thresholds_by_zone.*": {
                        "missing-zone": {"patrol_stress_at_least": 0.5},
                    },
                }
            )
        )
    with pytest.raises(ValueError, match="unsupported per-zone fields"):
        builder.build(
            _override_request(
                model_parameter_overrides={
                    "staff_operations.thresholds_by_zone.*": {
                        "sleeping": {"unknown_threshold": 0.5},
                    },
                }
            )
        )


def _draft(evacuees: int, seed: int, **extra):
    return InitialScenarioBuilder().build(
        InitialScenarioRequest(
            municipality="Synthetic municipality",
            disaster="earthquake",
            evacuees=evacuees,
            duration_days=1,
            seed=seed,
            **extra,
        )
    )


@pytest.mark.parametrize("evacuees", [10, 30, 100])
@pytest.mark.parametrize("seed", [0, 1, 2])
def test_default_drafts_have_no_approval_blockers(evacuees: int, seed: int) -> None:
    draft = _draft(evacuees, seed)
    assert draft.approval_blockers == ()
    assert draft.can_start


def test_default_templates_link_every_minor_and_are_recorded_as_assumptions() -> None:
    scenario = _draft(100, 7).scenario
    people = scenario.model_configs["population"]["people"]
    context = scenario.model_configs["population_context"]["people"]
    minors = [agent_id for agent_id, person in people.items() if person["age_years"] < 18]
    assert minors
    assert all(context[agent_id]["guardian_status"] == "accompanied" for agent_id in minors)
    assert all(context[agent_id]["parent_ids"] for agent_id in minors)
    assert SYNTHETIC_HOUSEHOLD_TEMPLATE_ID in scenario.model_configs["population"]["source_ids"]
    # Assumed templates are not operator input.
    assert OPERATOR_POPULATION_SOURCE_ID not in scenario.model_configs["population"]["source_ids"]
    source = next(
        row
        for row in scenario.provenance["sources"]
        if row["id"] == SYNTHETIC_HOUSEHOLD_TEMPLATE_ID
    )
    assert source["source_kind"] == "assumption"


def test_entered_household_shapes_replace_the_default_templates() -> None:
    unlinked = {
        "household_composition": {
            "templates": [
                {"template_id": f"unlinked-{size}", "members": [{"role": "unspecified"}] * size}
                for size in range(1, 6)
            ],
            "source_ids": ["SRC-TEST-UNLINKED-HOUSEHOLDS"],
        },
        "source_ids": ["SRC-TEST-UNLINKED-HOUSEHOLDS"],
    }
    draft = _draft(20, 42, population_conditions=unlinked)
    population_sources = draft.scenario.model_configs["population"]["source_ids"]
    assert SYNTHETIC_HOUSEHOLD_TEMPLATE_ID not in population_sources
    assert any("未成年者が" in row for row in draft.approval_blockers)


def test_adult_only_selection_drops_child_templates_instead_of_failing() -> None:
    draft = _draft(
        30,
        1,
        evacuation_selection={
            "age_band_multipliers": {"child": 0.0, "adult": 1.0, "older_adult": 1.0},
            "source_ids": ["SRC-TEST-ADULT-SELECTION"],
        },
    )
    people = draft.scenario.model_configs["population"]["people"]
    assert all(person["age_years"] >= 18 for person in people.values())
    assert draft.can_start


def test_the_core_builder_s_constants_are_python_s_today() -> None:
    """The core's builder holds what no screen request changes as constants (#299); they must be
    what Python makes now. Write them again with `native/core/tools/scenario_constants.py`."""
    from support.core_scenario_builder import constants_text
    from support.paths import FIXTURES

    path = FIXTURES.parent / "native" / "core" / "src" / "scenario" / "constants.json"
    assert path.read_text(encoding="utf-8") == constants_text(), (
        "native/core/src/scenario/constants.json is stale; "
        "run native/core/tools/scenario_constants.py"
    )


_CARE_SUPPORT_KINDS = (
    "caregiver_assistance",
    "privacy_accommodation",
    "mobility_assistance",
    "hygiene_support",
    "emotional_support",
    "language_access",
    "dependent_assistance",
)


@pytest.mark.parametrize(("rate", "evacuees", "seed"), [(1.0, 12, 42), (0.6, 300, 2026)])
def test_a_person_may_need_every_support_kind(rate: float, evacuees: int, seed: int) -> None:
    """The conditions can give one person all nine SupportKind values; PersonContext must hold
    them, or the draft fails depending on the seed (#713)."""
    conditions = {
        "medical_support_rate": rate,
        "medication_support_rate": rate,
        "care_support_need_rates": dict.fromkeys(_CARE_SUPPORT_KINDS, rate),
        "source_ids": ["SRC-TEST-ALL-SUPPORT-KINDS"],
    }
    scenario = _draft(evacuees, seed, population_conditions=conditions).scenario
    context = scenario.model_configs["population_context"]["people"]
    assert any(len(person.get("care_support_needs", ())) == 9 for person in context.values())


def test_rhythm_source_ids_are_kept_as_operator_references() -> None:
    """A daily rhythm's source IDs are operator-declared like the conditions' own; they get an
    operator source record instead of failing the Scenario's provenance check (#715)."""
    rhythm = {
        "rhythm_id": "early",
        "sleep_start_minute": 1260,
        "wake_minute": 300,
        "weight": 1.0,
        "source_ids": ["SRC-MY-SLEEP-SURVEY"],
    }
    draft = _draft(20, 42, population_conditions={"daily_rhythms": [rhythm]})
    assert "SRC-MY-SLEEP-SURVEY" in draft.scenario.model_configs["population"]["source_ids"]
    record = next(
        row for row in draft.scenario.provenance["sources"] if row["id"] == "SRC-MY-SLEEP-SURVEY"
    )
    assert record["source_kind"] == "operator"


@pytest.mark.parametrize(
    "policies",
    [
        {},
        {"queue_policy_id": "strict-fifo-queue-v1"},
        {"behavior_policy_id": "priority-rule-v1"},
        {"social_policy_id": "degroot-contact-v1"},
        {"information_policy_id": "hazard-information-v1"},
        {"relationship_policy_id": "duration-contact-trust-v1"},
    ],
)
def test_body_feedback_complete_v2_keeps_its_sleep_debt_balance_outside_the_suite(
    policies: dict[str, str],
) -> None:
    """body-feedback-complete-v2's coefficients and assumption go with the model, not with the
    whole suite: changing another domain keeps them (#734)."""
    scenario = InitialScenarioBuilder().build(_request(**policies)).scenario

    assert scenario.model_configs["policy_registry"]["body_dynamics"] == (
        "body-feedback-complete-v2"
    )
    assumption_ids = {item["id"] for item in scenario.provenance["assumptions"]}
    assert "ASM-SLEEP-DEBT-BALANCE-V1" in assumption_ids
    body = scenario.model_configs["body_dynamics"]
    assert body["awake_sleep_debt_minutes_per_minute"] == 0.5
    assert body["rest_sleep_debt_recovery_per_minute"] == 0.0


@pytest.mark.parametrize(
    "body_policy", ["body-feedback-complete-v1", "body-feedback-sleep-debt-v1"]
)
def test_other_body_models_keep_their_own_sleep_debt_coefficients(body_policy: str) -> None:
    scenario = InitialScenarioBuilder().build(_request(body_dynamics_policy_id=body_policy))

    body = scenario.scenario.model_configs["body_dynamics"]
    assert body["awake_sleep_debt_minutes_per_minute"] == 1.0
    assert body["rest_sleep_debt_recovery_per_minute"] == 0.25


def test_a_social_coefficient_override_keeps_the_selected_social_model_source() -> None:
    """The social config's source stays the selected model's when a coefficient is overridden
    (#735), as the override's assumption records it."""
    builder = InitialScenarioBuilder()
    baseline = builder.build(_override_request()).scenario
    overridden = builder.build(
        _override_request(
            model_parameter_overrides={"social_propagation.stress_spread_per_minute": 0.002}
        )
    ).scenario

    assert baseline.model_configs["social_propagation"]["source_id"] == (
        "ASM-BOSSE-AFFECT-CONTAGION-V1"
    )
    assumption = next(
        item
        for item in overridden.provenance["assumptions"]
        if item["subject"] == "social_propagation.stress_spread_per_minute"
    )
    assert assumption["source_id"] == "ASM-BOSSE-AFFECT-CONTAGION-V1"
    assert overridden.model_configs["social_propagation"]["stress_spread_per_minute"] == 0.002
    assert (
        overridden.model_configs["social_propagation"]["source_id"]
        == (baseline.model_configs["social_propagation"]["source_id"])
    )
