"""Extract reproducible facility-point receipts from a reviewed regional GeoJSON recipe."""

from __future__ import annotations

import argparse
from pathlib import Path

from build_static_site import shelter_files

from sheltersim.region.open_data import coordinate, encode, prepare_open_data


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("recipe", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("--shelter-csv", type=Path, required=True)
    args = parser.parse_args()
    shelters = shelter_files(csv_path=args.shelter_csv)
    completed = prepare_open_data(args.recipe, shelters)
    args.output.mkdir(parents=True, exist_ok=True)
    for code, document in completed.items():
        base = shelters["rows"].get(code)
        points = {}
        if base:
            for values in reversed(base["rows"]):
                row = dict(zip(base["columns"], values, strict=True))
                points[f"GSI-{row['共通ID']}"] = coordinate(row["緯度"], row["経度"])
        points.update(
            {
                key: coordinate(record["latitude"], record["longitude"])
                for key, record in document["facilities"].items()
            }
        )
        for kind, rows in document["hazards"].items():
            receipts: dict[str, dict] = {}
            for row in rows:
                point = points.get(row["facility_id"])
                if point is None or row["status"] == "unverified":
                    continue
                source = document["sources"][row["source_id"]]
                receipt = receipts.setdefault(
                    row["source_id"],
                    {
                        "schema_version": 1,
                        "municipality_code": code,
                        "kind": kind,
                        "source_id": row["source_id"],
                        "content_sha256": source["content_sha256"],
                        "coverage_sha256": source.get("coverage_sha256"),
                        "observations": {},
                    },
                )
                receipt["observations"][row["facility_id"]] = {
                    "longitude": point[0],
                    "latitude": point[1],
                    "status": row["status"],
                    "categories": row["categories"],
                }
            for identifier, receipt in receipts.items():
                (args.output / f"{code}-{identifier}.json").write_bytes(encode(receipt) + b"\n")


if __name__ == "__main__":
    main()
