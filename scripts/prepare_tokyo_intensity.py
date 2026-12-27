"""Capture official Tokyo 50 m measured-intensity mesh values at shelter coordinates."""

import argparse
import csv
import hashlib
import io
from decimal import Decimal, InvalidOperation
from pathlib import Path

from build_static_site import shelter_files

from sheltersim.region.open_data import HazardReceipt, encode


def mesh_code(latitude: str, longitude: str) -> str:
    # Tokyo's published diagram appends the latitude and longitude 0..19 indices
    # to the standard third-level mesh (30 by 45 arcseconds).
    lat, lon = Decimal(latitude), Decimal(longitude)
    if not 0 <= lat < 200 / Decimal(3) or not 100 <= lon < 180:
        raise ValueError("point outside the Japanese regional mesh grid")
    a, y = divmod(int(lat * 2400), 1600)
    b, x = divmod(int((lon - 100) * 1600), 1600)
    c, y = divmod(y, 200)
    d, x = divmod(x, 200)
    e, y = divmod(y, 20)
    f, x = divmod(x, 20)
    return f"{a:02}{b:02}{c}{d}{e}{f}{y:02}{x:02}"


def capture(source, rows, code, source_id):
    raw = source.read_bytes()
    reader = csv.DictReader(io.StringIO(raw.decode("cp932"), newline=""))
    if reader.fieldnames != ["50mメッシュコード", "計測震度"]:
        raise ValueError("expected the Tokyo measured-intensity mesh CSV")
    points = {}
    for row in rows["rows"]:
        place = dict(zip(rows["columns"], row, strict=True))
        try:
            mesh = mesh_code(place["緯度"], place["経度"])
        except (TypeError, InvalidOperation, ValueError):
            continue
        points[f"GSI-{place['共通ID']}"] = (mesh, float(place["緯度"]), float(place["経度"]))
    required = {mesh for mesh, _, _ in points.values()}
    found = {}
    for row in reader:
        mesh = row["50mメッシュコード"]
        if mesh in required:
            intensity = Decimal(row["計測震度"])
            if not 0 <= intensity <= 8 or found.setdefault(mesh, intensity) != intensity:
                raise ValueError(f"invalid intensity in mesh {mesh}")
    if not found:
        raise ValueError("no shelter mesh matched the Tokyo dataset")
    return HazardReceipt.model_validate(
        {
            "schema_version": 1,
            "municipality_code": code,
            "kind": "earthquake",
            "source_id": source_id,
            "content_sha256": hashlib.sha256(raw).hexdigest(),
            "observations": {
                key: {
                    "latitude": lat,
                    "longitude": lon,
                    "status": "intersects",
                    "categories": [f"計測震度 {found[mesh]}（50 mメッシュ {mesh}）"],
                }
                for key, (mesh, lat, lon) in points.items()
                if mesh in found
            },
        }
    )


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("csv", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("--shelter-csv", type=Path, required=True)
    parser.add_argument("--municipality-code", default="13107")
    parser.add_argument("--source-id", default="TOKYO-2022-SOUTH-INTENSITY")
    args = parser.parse_args()
    source = shelter_files(csv_path=args.shelter_csv)
    receipt = capture(
        args.csv, source["rows"][args.municipality_code], args.municipality_code, args.source_id
    )
    args.output.write_bytes(encode(receipt.model_dump(mode="json", exclude_none=True)) + b"\n")


if __name__ == "__main__":
    main()
