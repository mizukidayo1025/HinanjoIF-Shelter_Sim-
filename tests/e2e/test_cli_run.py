"""Computing frozen Scenarios as Runs of a Project from the CLI, as the screen computes them
(#450): `run`, then `inspect`, `compare` and `review` of those Runs, and `evaluate-models`.

Preparing and freezing a Scenario is checked in tests/integration/test_prepare_cli.py.
"""

from __future__ import annotations

import json
from pathlib import Path

import pytest
from support.paths import RESEARCH_OPERATIONAL_100_7D

from sheltersim import cli
from sheltersim.experiments.project_runs import KPI_LABELS, KPI_METRICS, project_api
from sheltersim.experiments.scenario import ScenarioSpec


class Cli:
    """Run CLI commands on one Project and return their JSON output."""

    def __init__(self, tmp_path: Path, capsys: pytest.CaptureFixture[str]) -> None:
        self.tmp_path, self.capsys = tmp_path, capsys
        self.project = ["--root", str(tmp_path / "projects"), "--project-id", "study"]

    def __call__(self, command: str, *arguments: str) -> dict:
        assert cli.main([command, *self.project, *arguments]) == 0
        return json.loads(self.capsys.readouterr().out)

    def frozen(self, scenario: ScenarioSpec, name: str) -> Path:
        source = self.tmp_path / f"{name}.json"
        source.write_text(scenario.canonical_json(), encoding="utf-8")
        frozen = self.tmp_path / f"{name}-approved.json"
        arguments = ["prepare", "--scenario", str(source), "--freeze", "--output", str(frozen)]
        assert cli.main(arguments) == 0
        self.capsys.readouterr()
        return frozen


def test_runs_are_computed_inspected_compared_and_reviewed_from_the_cli(
    tmp_path: Path, capsys: pytest.CaptureFixture[str], small_benchmark_scenario
) -> None:
    run = Cli(tmp_path, capsys)
    baseline = small_benchmark_scenario(60)
    document = json.loads(baseline.canonical_json())
    document["model_configs"]["behavior"]["temperature"] = 2.0
    candidate = ScenarioSpec.model_validate(document)

    computed = run("run", "--scenario", str(run.frozen(baseline, "baseline")), "--run-id", "a")
    run("run", "--scenario", str(run.frozen(candidate, "candidate")), "--run-id", "b", "--offline")

    assert computed["branch"]["status"] == "completed"
    assert computed["branch"]["computed_until"] == 60
    assert computed["llm_status"]["status"] == "not_requested"
    assert capsys.readouterr().err == ""
    record = run("inspect", "--run-id", "a", "--record")
    assert record["scenario_hash"] == computed["scenario_hash"]
    assert [branch["branch_id"] for branch in record["branches"]] == ["main"]
    evidence = run("inspect", "--run-id", "a", "--evidence")
    assert evidence["model_versions"] == record["model_versions"]
    assert run("inspect", "--run-id", "a", "--conversations")["turns"] == []
    page = run("inspect", "--run-id", "a", "--kpis", "--start", "10", "--limit", "5")
    assert [row["minute_index"] for row in page["items"]] == [10, 11, 12, 13, 14]
    # evaluate-models checks a plan's metrics against these names before computing (#733).
    assert set(page["items"][0]) - KPI_LABELS <= KPI_METRICS
    assert page["anchor_hash"] == computed["branch"]["checkpoint_hash"]
    rest = run(
        "inspect", "--run-id", "a", "--kpis", "--start", "10", "--cursor", page["next_cursor"]
    )
    assert rest["items"][0]["minute_index"] == 15

    report = tmp_path / "comparison.json"
    assert run("compare", "--baseline", "a", "--candidate", "b/main", "--output", str(report)) == {
        "report": str(report)
    }
    comparison = json.loads(report.read_text(encoding="utf-8"))
    (pair,) = comparison["pairs"]
    assert (pair["seed"], pair["common_range"], pair["final_minute"]) == (7, [0, 60], 59)
    assert pair["first_divergence"]["minute"] < 59
    stress = pair["final_metrics"]["stress_mean"]
    assert stress["delta"] == stress["candidate"] - stress["baseline"]
    summary = {item["metric"]: item for item in comparison["paired_summary"]}
    assert set(summary) == set(pair["final_metrics"])
    assert summary["stress_mean"]["paired_deltas"] == [stress["delta"]]
    same = run("compare", "--baseline", "a", "--candidate", "a", "--metric", "stress_mean")
    assert same["pairs"][0]["first_divergence"] is None

    review = run("review", "--run-id", "a", "--comparison", str(report))
    assert review["report"]["review"]["status"] == "rule_fallback"
    assert review["comparisons"] == comparison["pairs"]


def test_run_reports_the_llm_fallbacks_of_its_branch(
    tmp_path: Path,
    capsys: pytest.CaptureFixture[str],
    monkeypatch: pytest.MonkeyPatch,
    small_benchmark_scenario,
) -> None:
    """Without --offline where the LLM mode is replay with no tape and no API key, every LLM task
    of the Run falls back to the rule (nothing paid): the output's llm_status is the outcomes of
    its branch `main` (`GET …/branches/main/llm-status`) and stderr warns of them (#736)."""
    run = Cli(tmp_path, capsys)
    frozen = run.frozen(small_benchmark_scenario(600), "scenario")
    monkeypatch.setenv("SHELTERSIM_LLM_MODE", "replay")
    monkeypatch.delenv("ANTHROPIC_API_KEY", raising=False)

    assert cli.main(["run", *run.project, "--scenario", str(frozen), "--run-id", "a"]) == 0
    captured = capsys.readouterr()
    output = json.loads(captured.out)

    with project_api(tmp_path / "projects") as api:
        status = api.get(["study", "runs", "a", "branches", "main", "llm-status"])
    assert status["outcomes"]["status"] == "all_fallback"
    assert status["outcomes"]["fallback_count"] > 0
    assert output["llm_status"] == status["outcomes"]
    assert captured.err.startswith("warning: ")


def test_a_model_matrix_is_computed_as_runs_and_compared_by_seed(
    tmp_path: Path, capsys: pytest.CaptureFixture[str], small_benchmark_scenario
) -> None:
    run = Cli(tmp_path, capsys)
    scenario = tmp_path / "scenario.json"
    scenario.write_text(small_benchmark_scenario(30).canonical_json(), encoding="utf-8")
    plan = tmp_path / "plan.json"
    plan.write_text(
        json.dumps(
            {
                "schema_version": 1,
                "seeds": [1, 2],
                "variants": [
                    {"id": "base"},
                    {"id": "hungry", "parameters": {"psychology.hunger_growth": 0.01}},
                ],
                "metrics": ["stress_mean"],
            }
        ),
        encoding="utf-8",
    )
    output = tmp_path / "evaluation.json"
    arguments = ["--scenario", str(scenario), "--plan", str(plan), "--output", str(output)]

    evaluation = run("evaluate-models", *arguments)

    assert evaluation == json.loads(output.read_text(encoding="utf-8"))
    assert [row["run_id"] for row in evaluation["runs"]] == [
        "base-seed-1",
        "base-seed-2",
        "hungry-seed-1",
        "hungry-seed-2",
    ]
    (compared,) = evaluation["comparisons"]
    (stress,) = compared["metrics"]
    assert stress["paired_seed_count"] == 2
    by_run = {row["run_id"]: row["metrics"]["stress_mean"] for row in evaluation["runs"]}
    assert stress["paired_deltas"] == [
        by_run["hungry-seed-1"] - by_run["base-seed-1"],
        by_run["hungry-seed-2"] - by_run["base-seed-2"],
    ]
    # The same matrix computed again is refused before any Run starts.
    output.unlink()
    with pytest.raises(SystemExit):
        cli.main(["evaluate-models", *run.project, *arguments])
    assert "base-seed-1 exists" in capsys.readouterr().err


@pytest.mark.parametrize("seed", [2**53 + 1, 2**63, 2**64 + 7])
def test_a_scenario_with_a_seed_past_2_53_is_computed_as_a_run(
    tmp_path: Path, capsys: pytest.CaptureFixture[str], small_benchmark_scenario, seed: int
) -> None:
    """A Scenario's seed is any int from 0 (`ScenarioSpec.seed`; the core reads it as its text,
    tests/integration/test_scenario_seeds.py), so `run` makes and computes its Run, whose record
    keeps the seed (#699)."""
    run = Cli(tmp_path, capsys)
    document = json.loads(small_benchmark_scenario(30).canonical_json())
    document["seed"] = seed
    scenario = ScenarioSpec.model_validate(document)

    computed = run("run", "--scenario", str(run.frozen(scenario, "large")), "--run-id", "a")

    assert computed["branch"]["status"] == "completed"
    assert computed["branch"]["computed_until"] == 30
    assert run("inspect", "--run-id", "a", "--record")["seed"] == seed


def _evaluate_once(
    tmp_path: Path, capsys: pytest.CaptureFixture[str], base: ScenarioSpec, plan: dict
) -> tuple[list[str], str]:
    """`evaluate-models` of one matrix that is refused: the Runs it left and its error."""
    run = Cli(tmp_path, capsys)
    scenario = tmp_path / "scenario.json"
    scenario.write_text(base.canonical_json(), encoding="utf-8")
    plan_file = tmp_path / "plan.json"
    plan_file.write_text(json.dumps({"schema_version": 1, "seeds": [1], **plan}), encoding="utf-8")
    arguments = ["--scenario", str(scenario), "--plan", str(plan_file)]
    with pytest.raises(SystemExit):
        cli.main(
            ["evaluate-models", *run.project, *arguments, "--output", str(tmp_path / "e.json")]
        )
    projects = tmp_path / "projects"
    runs = sorted(str(path.parent.name) for path in projects.rglob("run.json"))
    return runs, capsys.readouterr().err


@pytest.mark.parametrize(
    ("plan", "error"),
    [
        (
            {"variants": [{"id": "base"}, {"id": "other"}], "metrics": ["stress_meen"]},
            "requested evaluation metric is missing",
        ),
        (
            {"variants": [{"id": "base"}, {"id": "v" * 60}], "metrics": ["stress_mean"]},
            "invalid artifact identifier",
        ),
    ],
)
def test_a_matrix_with_an_unknown_metric_or_run_id_is_refused_before_any_run(
    tmp_path: Path, capsys: pytest.CaptureFixture[str], small_benchmark_scenario, plan, error
) -> None:
    """The metrics and the Run IDs of every cell are checked before the first Run is computed,
    so the corrected matrix can be computed (#733)."""
    runs, err = _evaluate_once(tmp_path, capsys, small_benchmark_scenario(30), plan)

    assert error in err
    assert runs == []


@pytest.mark.parametrize(
    ("parameters", "error"),
    [
        (
            {"staff_operations.task_duration_minutes.cleaning": 15},
            "staff_operations task durations must define every registered task",
        ),
        (
            {"social_propagation.family_channel_strength": 5},
            "family_channel_strength must be finite and between 0 and 1",
        ),
    ],
)
def test_a_variant_the_core_refuses_is_refused_before_any_run(
    tmp_path: Path, capsys: pytest.CaptureFixture[str], parameters, error
) -> None:
    """The core builds the minute-0 world of every cell before the first Run is computed
    (#733): a variant it refuses leaves no Run of the variants before it."""
    document = json.loads(ScenarioSpec.load(RESEARCH_OPERATIONAL_100_7D).canonical_json())
    document["duration_minutes"] = 30
    document["scheduled_events"] = [
        event for event in document["scheduled_events"] if event["due_minute"] < 30
    ]
    base = ScenarioSpec.model_validate(document)
    plan = {
        "variants": [{"id": "base"}, {"id": "changed", "parameters": parameters}],
        "metrics": ["stress_mean"],
    }

    runs, err = _evaluate_once(tmp_path, capsys, base, plan)

    assert error in err
    assert runs == []


def test_compare_pairs_whose_kpi_rows_have_different_resource_columns(
    tmp_path: Path, capsys: pytest.CaptureFixture[str], small_benchmark_scenario
) -> None:
    """The pair of seed 7 holds a resource ledger (its KPI rows have the water_ml_* and
    food_meal_units_* columns) and the pair of seed 8 does not. Comparing both at once compares
    the metrics every pair has, and a --metric one pair lacks is unknown (#739)."""
    run = Cli(tmp_path, capsys)
    stocked = json.loads(small_benchmark_scenario(30).canonical_json())
    stocked["initial_stock"] = {
        "schema_version": 1,
        "warehouse_id": "warehouse-main",
        "zone_id": "sleeping",
        "water_ml": 100_000,
        "food_meal_units": 60,
        "source_ids": ["ASM-H01-TEST-INITIAL-STOCK-V1"],
    }
    plain = json.loads(small_benchmark_scenario(30).canonical_json())
    plain["seed"] = 8
    for name, document in (("stocked", stocked), ("plain", plain)):
        frozen = run.frozen(ScenarioSpec.model_validate(document), name)
        for side in ("a", "b"):
            run_id = f"{side}{1 if name == 'stocked' else 2}"
            run("run", "--scenario", str(frozen), "--run-id", run_id, "--offline")

    first = run("compare", "--baseline", "a1", "--candidate", "b1")
    assert "food_meal_units_delivered" in first["pairs"][0]["final_metrics"]
    second = run("compare", "--baseline", "a2", "--candidate", "b2")
    assert "food_meal_units_delivered" not in second["pairs"][0]["final_metrics"]

    both = run("compare", "--baseline", "a1", "a2", "--candidate", "b1", "b2")
    assert [pair["seed"] for pair in both["pairs"]] == [7, 8]
    for pair in both["pairs"]:
        assert set(pair["final_metrics"]) == set(second["pairs"][0]["final_metrics"])
    assert second["pairs"][0]["first_divergence"] == both["pairs"][1]["first_divergence"]
    assert [item["metric"] for item in both["paired_summary"]] == sorted(
        second["pairs"][0]["final_metrics"]
    )
    with pytest.raises(SystemExit):
        cli.main(
            [
                "compare",
                *run.project,
                *("--baseline", "a1", "a2", "--candidate", "b1", "b2"),
                *("--metric", "food_meal_units_delivered"),
            ]
        )
    assert "unknown metric: food_meal_units_delivered" in capsys.readouterr().err
