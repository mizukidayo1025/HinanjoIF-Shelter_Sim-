"""A Run that was computing when the server stopped is marked interrupted at the next start, and
computing it again reaches the same world as an uninterrupted Run (format v7, #427).
"""

from __future__ import annotations

import copy
import json

import pytest

from sheltersim.experiments.scenario import ScenarioSpec
from sheltersim.web.projects import ProjectAPI

# Run on every pull request on Windows and macOS too (pytest --os-subset, #380): the leases and
# locks of a Run are files.
pytestmark = pytest.mark.os_dependent

END = 60
STOPPED_AT = 20


def _end_digests(api: ProjectAPI) -> str:
    run, _, _ = api.files.reader("p", "r", "main").seek(END)
    return run.digests_json()


def test_an_interrupted_run_resumes_to_the_uninterrupted_world(
    tmp_path, monkeypatch, generated_previews, saved_project
):
    monkeypatch.setenv("SHELTERSIM_LLM_MODE", "offline")
    preview = generated_previews(duration_days=END / 1440)
    scenario = ScenarioSpec.model_validate(copy.deepcopy(preview["scenario"]))
    store = saved_project(tmp_path / "stopped", scenario)
    api = ProjectAPI(store, recover=False)
    try:
        api.submit("p", "r", "main", STOPPED_AT)
        api.wait_idle(timeout=120)
        # The server stopped while this Run was computing.
        with api.files.transaction():
            api.files.set_branch_status("p", "r", "main", "running")
    finally:
        api.close()

    api = ProjectAPI(store)
    try:
        restarted = api.get(["p", "runs", "r"])["status"]
        api.post(["p", "runs", "r", "resume"], {"branch_id": "main", "target_minute": END})
        api.wait_idle(timeout=120)
        finished = api.get(["p", "runs", "r"])["status"]
        stopped = _end_digests(api)
    finally:
        api.close()
    straight = ProjectAPI(saved_project(tmp_path / "uninterrupted", scenario), recover=False)
    try:
        straight.submit("p", "r", "main", END)
        straight.wait_idle(timeout=120)
        uninterrupted = _end_digests(straight)
    finally:
        straight.close()

    assert restarted == "interrupted"
    assert finished == "completed"
    assert json.loads(stopped) == json.loads(uninterrupted)


# A worker that computed its branch to the end and ended before `finish` set the final status:
# `compute` returned "completed" (the record at the "end" line, still `running`), then the process
# ended (killed, out of memory, power lost), as it may while an LLM Run's `review` asks its
# Provider.
_DIES_AFTER_COMPUTE = """
import os, sys
from sheltersim.web.stored_runs import FILES
from sheltersim.web.worker_process import compute

root, max_bytes, end = sys.argv[1], int(sys.argv[2]), int(sys.argv[3])
files = FILES.ProjectFiles(root, max_bytes)
lease = files.claim_branch("p", "r", "main")
with files.transaction():
    files.set_branch_status("p", "r", "main", "running")
status = compute(files, lease, "p", "r", "main", end, lambda: False)
print(status, flush=True)
os._exit(9)
"""


class _Ended:
    """A computation's process that has ended, and its outcome's connection at its end."""

    def recv(self):
        raise EOFError

    def close(self) -> None:
        pass

    def join(self) -> None:
        pass


@pytest.mark.parametrize("found_by", ["restart", "watcher"])
def test_a_branch_computed_to_its_end_whose_worker_ended_is_completed(
    tmp_path, monkeypatch, generated_previews, saved_project, found_by
):
    """A worker that ends after `compute` reached the Run's end and before `finish` set the
    status leaves its branch completed (#673), found by the next start (`recover_interrupted`) or
    by the server's watcher of the process (`ProjectAPI._watch`): the result is whole, and its
    report is made when it is first read. It was interrupted, with no minute left to resume and
    no report."""
    import subprocess
    import sys

    from sheltersim.web.projects import _Job

    monkeypatch.setenv("SHELTERSIM_LLM_MODE", "offline")
    preview = generated_previews(duration_days=END / 1440)
    scenario = ScenarioSpec.model_validate(copy.deepcopy(preview["scenario"]))
    store = saved_project(tmp_path / "ended", scenario)
    child = subprocess.run(
        [sys.executable, "-c", _DIES_AFTER_COMPUTE, str(store.root), str(store.max_bytes)]
        + [str(END)],
        capture_output=True,
        text=True,
        encoding="utf-8",
        timeout=300,
    )
    assert child.returncode == 9, child.stderr
    assert child.stdout.strip() == "completed"

    if found_by == "restart":
        api = ProjectAPI(store)
    else:
        api = ProjectAPI(store, recover=False, worker="process")
        api._watch(_Ended(), _Ended(), ("p", "r", "main"), _Job("main", None))
    try:
        record = json.loads(api.files.branch_record("p", "r", "main"))
        run_status = api.get(["p", "runs", "r"])["status"]
        report = api.get(["p", "runs", "r", "branches", "main", "report"])
    finally:
        api.close()

    assert (record["computed_until"], record["status"], run_status) == (
        END,
        "completed",
        "completed",
    )
    assert report != {"status": "not_generated"}, report


def test_a_branch_stopped_before_its_end_whose_worker_ended_is_interrupted(
    tmp_path, monkeypatch, saved_project
):
    """The watcher of a process that ended before the Run's end leaves its branch interrupted,
    to be resumed from its head (#673 keeps this)."""
    from sheltersim.web.projects import _Job

    monkeypatch.setenv("SHELTERSIM_LLM_MODE", "offline")
    store = saved_project(tmp_path)
    api = ProjectAPI(store, recover=False, worker="process")
    try:
        with api.files.transaction():
            api.files.set_branch_status("p", "r", "main", "running")
        api._watch(_Ended(), _Ended(), ("p", "r", "main"), _Job("main", None))
        record = json.loads(api.files.branch_record("p", "r", "main"))
        assert record["status"] == "interrupted"
        assert api.get(["p", "runs", "r"])["status"] == "interrupted"
    finally:
        api.close()
