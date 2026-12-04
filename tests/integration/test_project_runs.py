"""The CLI's Runs in a Project (experiments/project_runs.py): `compute_run`, which
`sheltersim run` calls, on a Run that is there already.

`sheltersim run` itself is checked in tests/e2e/test_cli_run.py.
"""

from __future__ import annotations

import pytest

from sheltersim.experiments.project_runs import (
    branch_record,
    compute_run,
    ensure_project,
    project_api,
    save_revision,
)
from sheltersim.web.stored_runs import llm_settings


def test_run_offline_refuses_a_stopped_run_kept_in_another_llm_mode(
    tmp_path, monkeypatch: pytest.MonkeyPatch, small_benchmark_scenario
) -> None:
    """A Run created in replay and stopped part way keeps its LLM mode (`llm.json`), so
    `sheltersim run --offline` with the same run-id and Scenario is refused; it must not go on
    in replay as if the flag were not there (#738)."""
    scenario = small_benchmark_scenario(8)
    root = tmp_path / "projects"

    monkeypatch.setenv("SHELTERSIM_LLM_MODE", "replay")
    with project_api(root) as api:
        ensure_project(api, "study")
        revision = save_revision(api, "study", scenario)
        api.post(
            ["study", "runs"],
            {
                "run_id": "a",
                "scenario_id": revision["scenario_id"],
                "scenario_version": revision["scenario_version"],
            },
        )
        api.post(["study", "runs", "a", "resume"], {"branch_id": "main", "target_minute": 3})
        api.wait_idle(timeout=120)
        assert branch_record(api, "study", "a", "main")["computed_until"] == 3
        kept = llm_settings(api.store, "study", "a")
        assert kept["mode"] == "replay"

        with pytest.raises(ValueError, match="LLM mode replay"):
            compute_run(api, "study", "a", scenario, offline=True)
        api.wait_idle(timeout=120)
        assert branch_record(api, "study", "a", "main")["computed_until"] == 3
        assert llm_settings(api.store, "study", "a") == kept

        # Without --offline the Run goes on in its own mode, as on the server.
        assert compute_run(api, "study", "a", scenario, offline=False)["computed_until"] == 8
