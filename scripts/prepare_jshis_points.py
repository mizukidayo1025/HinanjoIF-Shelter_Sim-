"""Acquire and validate J-SHIS public 250 m mesh observations for Sumida shelters."""

import concurrent.futures
import csv
import hashlib
import io
import json
from decimal import Decimal
from pathlib import Path
from urllib.error import HTTPError
from urllib.parse import urlencode
from urllib.request import urlopen

GSI = "https://hinanmap.gsi.go.jp/hinanjocp/defaultFtpData/csv/mergeFromCity_1.csv"
JSHIS = "https://www.j-shis.bosai.go.jp/map/api/"
PROBABILITY = "pshm/Y2024/AVR/TTL_MTTL/meshinfo.geojson"
GROUND = "sstrct/V4/meshinfo.geojson"
INDICATOR = "T30_I55_PS"
LAYERS = (
    (PROBABILITY, "JSHIS-Y2024-AVR-I55", {"attr": INDICATOR}),
    (GROUND, "JSHIS-V4-GROUND", {}),
)


def read(url, limit):
    with urlopen(url, timeout=30) as response:
        data = response.read(limit + 1)
    if len(data) > limit:
        raise ValueError("oversize public response")
    return data


def capture(layer, points):
    endpoint, source, options = layer
    raw = {}
    observations = {}
    for key, lat, lon in points:
        # A preliminary lookup groups points in the same 250 m standard mesh.
        grid = (int(Decimal(lat) * 480), int(Decimal(lon) * 320))
        if grid not in raw:
            url = (
                JSHIS
                + endpoint
                + "?"
                + urlencode(options | {"position": f"{lon},{lat}", "epsg": 4326}, safe=",")
            )
            try:
                raw[grid] = json.loads(read(url, 512_000))
            except HTTPError as error:
                detail = error.read(384).decode(errors="replace")
                raise ValueError(f"{source} {key}: HTTP {error.code} {detail}") from None
        data = raw[grid]
        expected = "Y2024" if endpoint == PROBABILITY else "V4"
        if (
            data["status"] != "Success"
            or data["metaData"]["version"] != expected
            or len(data["features"]) != 1
        ):
            raise ValueError(f"J-SHIS returned a mismatched mesh or version for {key}")
        feature = data["features"][0]
        if feature["geometry"]["type"] != "Polygon":
            raise ValueError("expected a J-SHIS mesh cell polygon")
        xs, ys = zip(*feature["geometry"]["coordinates"][0], strict=True)
        latitude, longitude = float(lat), float(lon)
        if not (min(xs) <= longitude <= max(xs) and min(ys) <= latitude <= max(ys)):
            raise ValueError("shelter outside returned J-SHIS mesh cell")
        props = feature["properties"]
        mesh = props["meshcode"]
        if mesh != data["metaData"]["meshcode"]:
            raise ValueError("inconsistent J-SHIS mesh code")
        if endpoint == PROBABILITY:
            probability = Decimal(props[INDICATOR])
            if not 0 <= probability <= 1:
                raise ValueError("invalid probability")
            labels = [f"30年以内に震度6弱以上 {probability * 100:.2f} %（250 mメッシュ {mesh}）"]
        else:
            speed, gain = Decimal(props["AVS"]), Decimal(props["ARV"])
            if not 0 < speed <= 2000 or not 0 < gain <= 30 or not props["JNAME"].strip():
                raise ValueError("invalid surface ground properties")
            labels = [
                f"{props['JNAME']}、AVS30 {speed} m/s、"
                f"最大速度増幅率 {gain}（250 mメッシュ {mesh}）"
            ]
        observations[key] = {
            "latitude": latitude,
            "longitude": longitude,
            "status": "intersects",
            "categories": labels,
        }
    digest = hashlib.sha256(json.dumps(list(raw.values()), sort_keys=True).encode()).hexdigest()
    return {
        "schema_version": 1,
        "municipality_code": "13107",
        "kind": "earthquake",
        "source_id": source,
        "content_sha256": digest,
        "observations": observations,
    }


def main():
    rows = csv.DictReader(io.StringIO(read(GSI, 20_000_000).decode("utf-8-sig"), newline=""))
    points = sorted(
        {
            ("GSI-" + row["共通ID"], row["緯度"], row["経度"])
            for row in rows
            if row["共通ID"].startswith("E13107")
            and row["共通ID"][-3] == "1"
            and row["施設・場所名"].strip()
            and row["緯度"]
            and row["経度"]
        }
    )
    if not points:
        raise ValueError("no Sumida shelter coordinates")
    target = Path("regional-sources")
    target.mkdir(exist_ok=True)
    with concurrent.futures.ThreadPoolExecutor(max_workers=2) as pool:
        futures = [pool.submit(capture, layer, points) for layer in LAYERS]
        failures = []
        for future in concurrent.futures.as_completed(futures):
            try:
                result = future.result()
            except (OSError, ValueError, KeyError) as error:
                failures.append(str(error))
                continue
            filename = target / (result["source_id"] + ".json")
            filename.write_text(
                json.dumps(result, sort_keys=True, ensure_ascii=False, separators=(",", ":")) + "\n"
            )
            print(filename, len(result["observations"]))
    if failures:
        raise ValueError("; ".join(failures))


if __name__ == "__main__":
    main()
