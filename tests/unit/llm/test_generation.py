"""`generate_initial_needs`: the synthetic initial needs an LLM writes into a Scenario."""

from __future__ import annotations

import json

from support.paths import SMALL_REPLAY

from sheltersim.experiments.scenario import ScenarioSpec
from sheltersim.llm.cache import ResponseTape
from sheltersim.llm.config import LLMMode, LLMSettings, ModelPrice
from sheltersim.llm.contracts import ProviderResponse
from sheltersim.llm.generation import generate_initial_needs
from sheltersim.llm.provider import LLMRouter


class FakeProvider:
    def __init__(self, response: str) -> None:
        self.response = response

    def complete(self, *, model_id, task, max_output_tokens, timeout_seconds):
        del task, max_output_tokens, timeout_seconds
        return ProviderResponse(
            text=self.response,
            model_id=model_id,
            input_tokens=2000,
            output_tokens=400,
            elapsed_ms=9.0,
        )


def _router(response: str, *, mode: LLMMode, tape: ResponseTape) -> LLMRouter:
    return LLMRouter(
        LLMSettings(
            mode=mode,
            api_key="test-only-key",
            max_api_calls=2,
            max_input_tokens=8192,
            max_output_tokens=2048,
            budget_usd=5.0,
            opus_price=ModelPrice(5.0, 25.0),
            haiku_price=ModelPrice(1.0, 5.0),
        ),
        provider=FakeProvider(response),
        tape=tape,
    )


def test_initial_needs_replayed_from_the_tape_make_the_same_scenario() -> None:
    """The recorded answer replayed from the tape makes the Scenario the Provider's answer made
    (the same hash to approve): the call's cost and cache hit stay out of its provenance (#693)."""
    scenario = ScenarioSpec.load(SMALL_REPLAY)
    response = json.dumps(
        {
            "profiles": [
                {
                    "id": profile.id,
                    "initial_needs": {"toilet_urgency": 0.1, "hunger": 0.2, "fatigue": 0.3},
                }
                for profile in scenario.profiles
            ]
        }
    )
    tape = ResponseTape()
    record_router = _router(response, mode=LLMMode.RECORD, tape=tape)
    recorded = generate_initial_needs(scenario, record_router)
    replay_router = _router("{}", mode=LLMMode.REPLAY, tape=tape)
    replayed = generate_initial_needs(scenario, replay_router)

    assert record_router.records[0].cache_hit is False
    assert record_router.records[0].estimated_cost_usd > 0
    assert replay_router.api_request_count == 0
    assert replay_router.records[0].cache_hit is True
    assert replayed.canonical_json() == recorded.canonical_json()
    provenance = recorded.provenance["llm_initial_needs"]
    assert "estimated_cost_usd" not in provenance
    assert "cache_hit" not in provenance
    assert provenance["output_hash"] == replayed.provenance["llm_initial_needs"]["output_hash"]
