from __future__ import annotations

import importlib
import io
import json
from email.message import Message
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parents[3]
RECIPE = ROOT / "deploy/region-data/census-2020.json"


@pytest.fixture
def commands(monkeypatch):
    monkeypatch.syspath_prepend(str(ROOT / "scripts"))
    return importlib.import_module("probe_estat"), importlib.import_module(
        "update_estat_population"
    )


class Response(io.BytesIO):
    status = 200

    def __init__(self, body, media_type):
        super().__init__(body)
        self.headers = Message()
        self.headers["Content-Type"] = media_type


@pytest.mark.parametrize("fault", ["html", "timeout"])
def test_api_failure_preserves_last_verified_receipt(
    tmp_path, commands, monkeypatch, capsys, fault
):
    probe, updater = commands
    original = (RECIPE.parent / "population/13107.json").read_bytes()
    destination = tmp_path / "13107.json"
    destination.write_bytes(original)

    class Opener:
        def open(self, url, *, timeout):
            if fault == "timeout":
                raise TimeoutError(url)
            return Response(
                b"<html>Request Rejected; Support ID 1234567890</html>", "text/html; charset=utf-8"
            )

    monkeypatch.setattr(probe, "build_opener", lambda *_: Opener())
    assert updater.update(RECIPE, app_id="test-secret", output_dir=tmp_path) == 1
    assert destination.read_bytes() == original
    assert not (tmp_path / "14100.json").exists()
    output = capsys.readouterr()
    assert "test-secret" not in output.out + output.err
    assert "Support ID" not in output.out
    assert ("1234567890" if fault == "html" else "TimeoutError") in output.out


def test_transfer_validates_both_axes_before_replacing_live_receipt(tmp_path, commands):
    _, updater = commands
    imported = tmp_path / "incoming"
    imported.mkdir()
    destination = tmp_path / "live"
    destination.mkdir()
    original = (RECIPE.parent / "population/13107.json").read_bytes()
    (destination / "13107.json").write_bytes(original)
    modified = json.loads(original)
    modified["tables"]["0003445278"].pop()
    (imported / "13107.json").write_text(json.dumps(modified), encoding="utf-8")
    (imported / "14100.json").write_bytes((RECIPE.parent / "population/14100.json").read_bytes())

    assert updater.update(RECIPE, import_dir=imported, output_dir=destination) == 1
    assert (destination / "13107.json").read_bytes() == original
    assert (destination / "14100.json").is_file()
