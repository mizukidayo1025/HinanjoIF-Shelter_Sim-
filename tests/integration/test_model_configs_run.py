"""A model config the Scenario's checks accept is one the core's Run computes.

`ScenarioSpec` (with the Scenario author's checks of `scenario_authoring.configs`) either refuses a
config before the Scenario is frozen, or the core's Run (`PlainRun`) reads it to the end: the Run
does not stop at its first ticks on a config nothing refused before.
"""

from __future__ import annotations

import json
from typing import Any

import pytest
from pydantic import ValidationError
from support.paths import BASELINE_100_7D

from sheltersim import native
from sheltersim.experiments.scenario import ScenarioSpec

PLAIN = native.rules("plain")

# The coefficients the rules read during the Run, each of which stopped it when it was an int
# (#741): `body_dynamics.<name>`, and `information_spread.query_threshold`.
_COEFFICIENTS = (
    "body_dynamics.affect_transfer_rate",
    "body_dynamics.relationship_trust_gain",
    "body_dynamics.relationship_trust_decay_per_day",
    "body_dynamics.social_action_affect_transfer",
    "body_dynamics.complaint_reassurance_gain",
    "body_dynamics.correction_uncertainty_reduction",
    "body_dynamics.correction_reassurance_gain",
    "information_spread.query_threshold",
)


def _ran(spec: ScenarioSpec, minutes: int) -> tuple[int, str]:
    run = PLAIN.PlainRun.from_scenario(spec.canonical_json().encode())
    return run.advance(minutes), run.metrics_digest()


def _with_a_correction(document: dict[str, Any]) -> dict[str, Any]:
    """A rumor at minute 0 and its correction at minute 3 in the first person's zone."""
    first = document["profiles"][0]
    document["scheduled_events"] = [
        *document["scheduled_events"],
        {
            "id": "rumor-event",
            "due_minute": 0,
            "sequence": 900,
            "event_type": "information_rumor",
            "payload": {
                "message_id": "claim-water-1",
                "truth_status": "unknown",
                "origin_agent_id": first["id"],
            },
            "source_id": "scenario-rumor-source",
        },
        {
            "id": "correction-event",
            "due_minute": 3,
            "sequence": 901,
            "event_type": "information_correction",
            "payload": {
                "message_id": "claim-water-1",
                "zone_id": first["initial_zone_id"],
                "belief": "verified",
            },
            "source_id": "staff-notice-source",
            "causation_id": "rumor-event",
        },
    ]
    return document


@pytest.mark.parametrize("coefficient", _COEFFICIENTS)
def test_a_coefficient_written_as_an_int_runs_as_the_float_does(
    generated_scenario: Any, coefficient: str
) -> None:
    """`1` passes the Scenario's checks as a number within range, and the Run reads it as `1.0`
    (#741). Before, the Run stopped at the minute a rule first read it: a social contact, a
    support's completion, a correction, or the query threshold at minute 0."""
    minutes = 60
    section, name = coefficient.split(".")
    outcomes = []
    for number in (1, 1.0):
        document = _with_a_correction(generated_scenario.model_dump(mode="json"))
        document["model_configs"][section][name] = number
        spec = ScenarioSpec.model_validate(document)
        assert type(json.loads(spec.canonical_json())["model_configs"][section][name]) is type(
            number
        )
        outcomes.append(_ran(spec, minutes))

    assert outcomes[0] == outcomes[1]
    assert outcomes[0][0] == minutes


@pytest.mark.parametrize(
    ("queues", "runs"),
    [
        ({}, True),
        ({"retry_delay_minutes": 10}, True),
        ({"queue_capacity_by_facility": {}}, True),
        ({"queue_capacity_by_facility": {"toilet_1": 0}}, True),
        ({"schema_version": 1, "queue_capacity_by_facility": {"toilet_1": -1}}, False),
        ({"schema_version": 2}, False),
    ],
)
def test_a_queue_config_is_refused_before_the_run_or_computed(
    queues: dict[str, Any], runs: bool
) -> None:
    """The choice of a facility reads `facility_queues` under either queue model (#742): a config
    without `schema_version` runs, and one it cannot read is refused before the Run. Before, each
    passed the checks and the Run stopped at minute 0."""
    document = json.loads(BASELINE_100_7D.read_text(encoding="utf-8"))
    document["model_configs"]["facility_queues"] = queues
    if not runs:
        with pytest.raises(ValidationError):
            ScenarioSpec.model_validate(document)
        return
    assert _ran(ScenarioSpec.model_validate(document), 30)[0] == 30
