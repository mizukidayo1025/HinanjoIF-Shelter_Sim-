"""Publish compact national statistics by municipality and grid, never as a single browser asset."""

from __future__ import annotations

import gzip
import json
import re
from pathlib import Path

POPULATION_MESH = "japan-500m-r6.csv.gz"
CENSUS = "japan-2020.json.gz"


def publish_national_data(source: Path, output: Path) -> dict[str, bool]:
    capabilities = {"mesh": False, "census": False}
    mesh = source / POPULATION_MESH
    census = source / CENSUS
    if mesh.is_file():
        blocks: dict[str, dict] = {}
        with gzip.open(mesh, "rt", encoding="ascii") as stream:
            origin, checksum = stream.readline().strip().split(",")
            if origin != "MLIT-500M-R6" or not re.fullmatch(r"[0-9a-f]{64}", checksum):
                raise ValueError("invalid MLIT mesh data provenance")
            for line in stream:
                code, baseline, projected = line.strip().split(",")
                if not re.fullmatch(r"\d{8}[1-4]", code):
                    raise ValueError("invalid published population mesh code")
                if any(s and not re.fullmatch(r"\d{1,6}\.\d", s) for s in (baseline, projected)):
                    raise ValueError("invalid published population mesh value")
                blocks.setdefault(code[:6], {})[code] = [
                    float(s) if s else None for s in (baseline, projected)
                ]
        mesh_dir = output / "population-mesh"
        mesh_dir.mkdir(parents=True)
        for block, cells in sorted(blocks.items()):
            document = {
                "schema_version": 1,
                "block": block,
                "upstream_sha256": checksum,
                "cells": cells,
            }
            (mesh_dir / f"{block}.json").write_text(json.dumps(document, separators=(",", ":")))
        capabilities["mesh"] = True
    if census.is_file():
        with gzip.open(census, "rt", encoding="ascii") as stream:
            document = json.load(stream)
        if document.get("schema_version") != 1 or document.get("household_table") != "0003445278":
            raise ValueError("unexpected e-Stat sources for the nationwide distributions")
        census_dir = output / "census"
        census_dir.mkdir(parents=True)
        for code, (age_table, ages, households) in document["regions"].items():
            if (
                not re.fullmatch(r"\d{5}", code)
                or not re.fullmatch(r"80030067\d{2}", age_table)
                or ages is None
                and households is None
            ):
                raise ValueError("invalid census municipality or class schema")
            for values, size in ((ages, 16), (households, 10)):
                if values is None:
                    continue
                if len(values) != size or any(
                    type(n) is not int or not 0 <= n <= 10**9 for n in values
                ):
                    raise ValueError("invalid census count or class schema")
                if sum(values) <= 0:
                    raise ValueError("empty census distribution")
            data = {
                "schema_version": 1,
                "municipality_code": code,
                "age_table": age_table,
                "ages": ages,
                "households": households,
            }
            (census_dir / f"{code}.json").write_text(json.dumps(data, separators=(",", ":")))
        capabilities["census"] = True
    return capabilities
