"""The default model suite of newly authored Scenarios (`experiments/model_suite.py`): it is
installed whole or not at all, and only an installed suite is recorded in the provenance (#732).
"""

from __future__ import annotations

import json

from support.paths import SMALL_REPLAY

from sheltersim.contracts.policies import selected_models
from sheltersim.experiments.model_suite import (
    CORE_MODEL_SUITE_SOURCE_ID,
    SLEEP_DEBT_BALANCE_SOURCE_ID,
    apply_default_model_suite,
    install_default_model_suite,
)
from sheltersim.experiments.scenario import ScenarioSpec


def _small_replay(**behavior: object) -> dict:
    document = json.loads(SMALL_REPLAY.read_text(encoding="utf-8"))
    document["schema_version"] = 3
    document["model_configs"]["behavior"].update(behavior)
    return document


def test_configs_left_outside_the_suite_keep_their_authored_models():
    configs = {
        "behavior": {"policy": "utility-softmax-v1"},
        "body_dynamics": {"affect_policy": "trust-weighted-positive-negative-v1"},
    }

    result = install_default_model_suite(configs)

    # The affect variant is an explicit input, so no suite is installed, nor any member of it.
    assert result == configs


def test_a_scenario_left_outside_the_suite_keeps_its_behavior_model():
    document = _small_replay()
    document["model_configs"]["body_dynamics"] = {
        "affect_policy": "trust-weighted-positive-negative-v1"
    }
    scenario = ScenarioSpec.model_validate(document)

    assert apply_default_model_suite(scenario) == scenario


def test_a_priority_rule_scenario_does_not_claim_the_suite_in_its_provenance():
    document = _small_replay(policy="priority-rule-v1", source_id="ASM-PRIORITY-RULE-BEHAVIOR-V1")
    document["model_configs"]["behavior"].pop("decision_interval_minutes")
    scenario = ScenarioSpec.model_validate(document)

    applied = apply_default_model_suite(scenario)

    assert "policy_registry" not in applied.model_configs
    assert selected_models(applied.model_configs) == selected_models(scenario.model_configs)
    source_ids = [item.get("id") for item in applied.provenance.get("sources", [])]
    assumptions = applied.provenance.get("model_assumption_ids", [])
    assert CORE_MODEL_SUITE_SOURCE_ID not in source_ids
    assert CORE_MODEL_SUITE_SOURCE_ID not in assumptions
    assert SLEEP_DEBT_BALANCE_SOURCE_ID not in assumptions
