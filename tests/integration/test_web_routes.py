"""Page routing of the local server: the screen is at / (#376).

/index.html goes to / with the query kept; the earlier paths are not redirected (#434). The
screen's files are checked in tests/integration/test_demo_v2_routes.py. /api/v1/llm answers
whether the AI's features are ON (#581). A Project POST whose id is not a string is refused, not
an error of the server.
"""

from __future__ import annotations

import json
from pathlib import Path

import pytest


def test_index_html_redirects_to_the_screen_with_the_query(
    tmp_path: Path, bare_request_handler
) -> None:
    handler, statuses, headers, _ = bare_request_handler(tmp_path)
    handler.path = "/index.html?project=sample&run=run-one&branch=main"

    handler.do_GET()

    assert statuses == [302]
    assert headers["Location"] == "/?project=sample&run=run-one&branch=main"
    assert headers["Cache-Control"] == "no-store"


def test_index_html_without_a_query_redirects_to_the_bare_screen(
    tmp_path: Path, bare_request_handler
) -> None:
    handler, statuses, headers, _ = bare_request_handler(tmp_path)
    handler.path = "/index.html"

    handler.do_GET()

    assert statuses == [302]
    assert headers["Location"] == "/"


@pytest.mark.parametrize(("mode", "available"), [("offline", False), ("replay", True)])
def test_the_llm_status_route_answers_the_server_s_llm_mode(
    tmp_path: Path,
    bare_request_handler,
    monkeypatch: pytest.MonkeyPatch,
    mode: str,
    available: bool,
) -> None:
    monkeypatch.setenv("SHELTERSIM_LLM_MODE", mode)
    handler, statuses, _, output = bare_request_handler(tmp_path)
    handler.path = "/api/v1/llm"

    handler.do_GET()

    assert statuses == [200]
    answer = json.loads(output.getvalue())
    assert (answer["available"], answer["mode"]) == (available, mode)


def test_the_llm_status_route_refuses_a_query(tmp_path: Path, bare_request_handler) -> None:
    handler, statuses, _, _ = bare_request_handler(tmp_path)
    handler.path = "/api/v1/llm?x=1"

    handler.do_GET()

    assert statuses == [409]


@pytest.mark.parametrize("branch_id", [5, ["main"], None, {"b": 1}])
def test_resume_with_a_branch_id_that_is_not_a_string_is_refused(
    tmp_path: Path, bare_request_handler, branch_id
) -> None:
    """`POST runs/{run}/resume` with a branch_id that is no string is the browser's refusal (409
    `invalid artifact identifier`): it was a TypeError, which the server answered with 500
    `project operation failed` (#675)."""
    from email.message import Message
    from io import BytesIO

    handler, statuses, _, output = bare_request_handler(tmp_path)
    raw = json.dumps({"branch_id": branch_id, "target_minute": 30}).encode()
    handler.headers = Message()
    handler.headers["Content-Type"] = "application/json"
    handler.headers["Content-Length"] = str(len(raw))
    handler.rfile = BytesIO(raw)
    handler.path = "/api/v1/projects/p/runs/r/resume"

    handler.do_POST()

    assert statuses == [409]
    assert json.loads(output.getvalue()) == {
        "code": "storage_conflict",
        "error": "invalid artifact identifier",
    }
