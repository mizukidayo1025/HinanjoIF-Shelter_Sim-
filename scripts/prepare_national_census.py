"""Capture compact nationwide 2020 census age and household distributions from e-Stat."""

import argparse
import concurrent.futures
import gzip
import json
import os
import re
from collections import defaultdict
from pathlib import Path

from probe_estat import measure

TABLES = {
    "0003445097": ("cat03", [f"{n:02}" for n in range(21)] + ["24", "R6"],
                   {"cdTab": "2020_01", "cdCat01": "0", "cdCat02": "0"}, "人"),
    "0003445278": ("cat01", [f"{n:02}" for n in range(11)], {"cdTab": "2020_16"}, "世帯"),
}
LIMIT = 4000


def capture(table, key, areas=None):
    axis, categories, filters, unit = TABLES[table]
    params = {
        "statsDataId": table, "cdTime": "2020000000", "limit": LIMIT,
        f"cdCat{axis[3:]}": ",".join(categories), **filters,
    }
    if areas is not None:
        params["cdArea"] = ",".join(areas)
    rows = defaultdict(dict)
    start = 1
    while True:
        document = measure("getStatsData", dict(params, startPosition=start), key)
        if document is None:
            raise ValueError("e-Stat rejected the request")
        data = document["STATISTICAL_DATA"]
        meta = data["TABLE_INF"]
        if (meta["@id"], meta["STAT_NAME"]["@code"], str(meta["SURVEY_DATE"])) != (
            table, "00200521", "202010",
        ):
            raise ValueError("census table identity changed")
        cells = data["DATA_INF"]["VALUE"]
        if not isinstance(cells, list):
            cells = [cells]
        for cell in cells:
            code, category = cell["@area"], cell[f"@{axis}"]
            if (
                re.fullmatch(r"\d{5}", code)
                and category in categories
                and cell["@time"] == "2020000000"
                and cell["@unit"] == unit
                and re.fullmatch(r"\d{1,10}", str(cell.get("$", "")))
                and not cell.get("@annotation")
            ):
                if category in rows[code]:
                    raise ValueError("duplicate census cell")
                rows[code][category] = int(cell["$"])
        info = data["RESULT_INF"]
        if "NEXT_KEY" not in info:
            if start + len(cells) - 1 != int(info["TOTAL_NUMBER"]):
                raise ValueError("incomplete census pagination")
            break
        next_key = int(info["NEXT_KEY"])
        if next_key != start + len(cells) or next_key <= start:
            raise ValueError("invalid census pagination")
        start = next_key
    return rows


def national_population(key):
    # The age table's default key range includes prefectures and designated cities only.
    # The municipal household table supplies the explicit area keys for the age requests.
    households = capture("0003445278", key)
    areas = sorted(code for code in households if code[:2] in {f"{n:02}" for n in range(1, 48)})
    chunks = [areas[start:start + 60] for start in range(0, len(areas), 60)]
    ages = {}
    with concurrent.futures.ThreadPoolExecutor(max_workers=3) as pool:
        for rows in pool.map(lambda codes: capture("0003445097", key, codes), chunks):
            ages.update(rows)
    result = {}
    for code in sorted(ages.keys() & households.keys()):
        age, home = ages[code], households[code]
        if any(not set(spec[1]) <= row.keys() for spec, row in zip(TABLES.values(), (age, home), strict=True)):
            continue
        bands = [age[f"{n:02}"] for n in range(1, 21)] + [age["R6"]]
        sizes = [home[f"{n:02}"] for n in range(1, 11)]
        if sum(bands) == age["00"] - age["24"] > 0 and sum(sizes) == home["00"] > 0:
            result[code] = [bands, sizes]
    if len(result) < 1700 or result.get("13107", [[0], [0]])[0][0] != 10445 or result.get("13107", [[0], [0]])[1][0] != 75960:
        raise ValueError(f"only {len(result)} areas or reviewed Sumida references did not reconcile")
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output", type=Path)
    parser.add_argument("--discover", action="store_true")
    args = parser.parse_args()
    key = os.environ.get("ESTAT_APP_ID")
    if not key:
        parser.error("ESTAT_APP_ID is required")
    if args.discover:
        results = {}
        for term in ("年齢 市区町村", "年齢", "人口等基本集計"):
            answer = measure("getStatsList", {
                "statsCode": "00200521", "surveyYears": "2020", "searchWord": term,
                "limit": 500, "searchKind": 2,
            }, key)
            results[term] = answer["DATALIST_INF"].get("TABLE_INF", []) if answer else []
        def inspect(table):
            answer = measure("getStatsData", {
                "statsDataId": table, "cdArea": "27218", "cdTime": "2020000000",
                "limit": 500, "metaGetFlg": "Y",
            }, key)
            if not answer:
                return table, None
            entry = answer["STATISTICAL_DATA"]
            info = {k: entry[k] for k in ("TABLE_INF", "RESULT_INF", "DATA_INF")}
            info["axes"] = [item for item in entry["CLASS_INF"]["CLASS_OBJ"] if item["@id"] not in {"area", "time"}]
            return table, info
        tables = [f"{number:010}" for number in range(3445081, 3445099)] + ["8003006751"]
        with concurrent.futures.ThreadPoolExecutor(max_workers=4) as pool:
            results.update((table, info) for table, info in pool.map(inspect, tables) if info is not None)
        args.output.parent.mkdir(parents=True, exist_ok=True)
        args.output.write_text(json.dumps(results, ensure_ascii=False), encoding="utf-8")
        return
    # Complete validation precedes any output write. The app ID never enters the artifact.
    rows = national_population(key)
    args.output.parent.mkdir(parents=True, exist_ok=True)
    args.output.write_bytes(gzip.compress(json.dumps(
        {"schema_version": 1, "tables": list(TABLES), "regions": rows},
        separators=(",", ":"),
    ).encode(), mtime=0))
    print(f"{len(rows)} areas reconcile on both census axes")


if __name__ == "__main__":
    main()
