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

HOUSEHOLD_TABLE = "0003445278"
AGE_TABLES = {
    "01": "8003006783",
    "02": "8003006747",
    "03": "8003006760",
    "04": "8003006765",
    "05": "8003006766",
    "06": "8003006791",
    "07": "8003006755",
    "08": "8003006756",
    "09": "8003006769",
    "10": "8003006778",
    "11": "8003006762",
    "12": "8003006752",
    "13": "8003006792",
    "14": "8003006761",
    "15": "8003006774",
    "16": "8003006784",
    "17": "8003006771",
    "18": "8003006753",
    "19": "8003006758",
    "20": "8003006775",
    "21": "8003006782",
    "22": "8003006767",
    "23": "8003006757",
    "24": "8003006776",
    "25": "8003006787",
    "26": "8003006764",
    "27": "8003006751",
    "28": "8003006777",
    "29": "8003006763",
    "30": "8003006772",
    "31": "8003006790",
    "32": "8003006754",
    "33": "8003006779",
    "34": "8003006785",
    "35": "8003006793",
    "36": "8003006759",
    "37": "8003006780",
    "38": "8003006781",
    "39": "8003006786",
    "40": "8003006768",
    "41": "8003006788",
    "42": "8003006749",
    "43": "8003006789",
    "44": "8003006770",
    "45": "8003006773",
    "46": "8003006750",
    "47": "8003006748",
}
AGE_CATEGORIES = [f"{number * 10:04}" for number in range(1, 21)]

LIMIT = 4000


def capture(table, key, areas=None):
    is_age = table in AGE_TABLES.values()
    categories = AGE_CATEGORIES if is_age else [f"{n:02}" for n in range(11)]
    unit = "人" if is_age else "世帯"
    filters = {"cdCat02": "1"} if is_age else {"cdTab": "2020_16", "cdTime": "2020000000"}
    params = {"statsDataId": table, "limit": LIMIT, "cdCat01": ",".join(categories), **filters}
    if areas is not None:
        params["cdArea"] = ",".join(areas)
    rows = defaultdict(dict)
    start = 1
    while True:
        for _ in range(2):
            document = measure(
                "getStatsData", dict(params, startPosition=start), key, allow_empty=is_age
            )
            if document is not None:
                break
        if document is None:
            raise ValueError(f"e-Stat rejected census table {table}")
        if int(document["RESULT"]["STATUS"]) == 1 and is_age and start == 1:
            return {}  # The selected municipality keys have no rows in this table.
        data = document["STATISTICAL_DATA"]
        meta = data["TABLE_INF"]
        if (meta["@id"], meta["STAT_NAME"]["@code"], str(meta["SURVEY_DATE"])) != (
            table,
            "00200521",
            "202010",
        ):
            raise ValueError("census table identity changed")
        cells = data["DATA_INF"]["VALUE"]
        if not isinstance(cells, list):
            cells = [cells]
        for cell in cells:
            code, category = cell["@area"], cell["@cat01"]
            if (
                re.fullmatch(r"\d{5}", code)
                and category in categories
                and (cell.get("@cat02") == "1" if is_age else cell.get("@time") == "2020000000")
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
    households = capture(HOUSEHOLD_TABLE, key)
    groups = [
        (table, sorted(code for code in households if code.startswith(pref)))
        for pref, table in AGE_TABLES.items()
    ]
    chunks = [
        (table, codes[start : start + 60])
        for table, codes in groups
        for start in range(0, len(codes), 60)
    ]
    ages = {}
    with concurrent.futures.ThreadPoolExecutor(max_workers=3) as pool:
        for rows in pool.map(lambda group: capture(group[0], key, group[1]), chunks):
            ages.update(rows)
    result = {}
    for code in sorted(ages.keys() | households.keys()):
        if code[:2] not in AGE_TABLES:
            continue
        age, home = ages.get(code, {}), households.get(code, {})
        bands = None
        sizes = None
        if set(AGE_CATEGORIES) <= age.keys():
            values = [age[f"{n * 10:04}"] for n in range(2, 17)] + [age["0200"]]
            if (
                sum(values[:3]) == age["0170"]
                and sum(values[3:13]) == age["0180"]
                and sum(values[13:]) == age["0190"]
                and 0 < sum(values) <= age["0010"]
            ):
                bands = values
        if len(home) == 11:
            counts = [home[f"{n:02}"] for n in range(1, 11)]
            if sum(counts) == home["00"] > 0:
                sizes = counts
        if bands or sizes:
            result[code] = [AGE_TABLES[code[:2]], bands, sizes]
    print(
        f"Reconciled {sum(row[1] is not None for row in result.values())} age and "
        f"{sum(row[2] is not None for row in result.values())} household distributions",
        flush=True,
    )
    if len(result) < 1700 or (result.get("27218", [None, None])[1] or [0])[0] != 4110:
        raise ValueError(f"only {len(result)} areas or reviewed Daito reference did not reconcile")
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
            answer = measure(
                "getStatsList",
                {
                    "statsCode": "00200521",
                    "surveyYears": "2020",
                    "searchWord": term,
                    "limit": 500,
                    "searchKind": 2,
                },
                key,
            )
            results[term] = answer["DATALIST_INF"].get("TABLE_INF", []) if answer else []

        def inspect(table):
            answer = measure(
                "getStatsData",
                {
                    "statsDataId": table,
                    "cdArea": "27218",
                    "cdTime": "2020000000",
                    "limit": 500,
                    "metaGetFlg": "Y",
                },
                key,
            )
            if not answer:
                return table, None
            entry = answer["STATISTICAL_DATA"]
            info = {k: entry[k] for k in ("TABLE_INF", "RESULT_INF", "DATA_INF")}
            info["axes"] = [
                item
                for item in entry["CLASS_INF"]["CLASS_OBJ"]
                if item["@id"] not in {"area", "time"}
            ]
            return table, info

        tables = [f"{number:010}" for number in range(3445081, 3445099)] + ["8003006751"]
        with concurrent.futures.ThreadPoolExecutor(max_workers=4) as pool:
            results.update(
                (table, info) for table, info in pool.map(inspect, tables) if info is not None
            )
        args.output.parent.mkdir(parents=True, exist_ok=True)
        args.output.write_text(json.dumps(results, ensure_ascii=False), encoding="utf-8")
        return
    # Complete validation precedes any output write. The app ID never enters the artifact.
    rows = national_population(key)
    args.output.parent.mkdir(parents=True, exist_ok=True)
    args.output.write_bytes(
        gzip.compress(
            json.dumps(
                {"schema_version": 1, "household_table": HOUSEHOLD_TABLE, "regions": rows},
                separators=(",", ":"),
            ).encode(),
            mtime=0,
        )
    )
    print(f"{len(rows)} areas have verified census data")


if __name__ == "__main__":
    main()
