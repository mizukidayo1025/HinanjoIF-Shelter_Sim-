"""Refresh reviewed e-Stat tables or validate receipts transferred from another machine."""

from __future__ import annotations

import argparse
import os
import re
import sys
import tempfile
from collections import defaultdict
from datetime import UTC, datetime
from itertools import batched
from pathlib import Path

from probe_estat import measure

from sheltersim.region.open_data import (
    EStatReceipt,
    Recipe,
    encode,
    read_snapshot,
    verified_population,
)
from sheltersim.region.providers import _class_label_maps


def observations(table, codes, app_id):
    params = {
        "statsDataId": table.table_id,
        "cdTime": table.period_code,
        "cdArea": ",".join(codes),
        "metaGetFlg": "Y",
        "cntGetFlg": "N",
        "limit": "5000",
    }
    filters = table.categories | {table.dimension: ",".join(table.check.labels)}
    for axis, selected in filters.items():
        params["cdTab" if axis == "tab" else f"cdCat{axis[3:]}"] = selected
    document = measure("getStatsData", params, app_id)
    if document is None:
        raise ValueError("e-Stat request failed")
    data = document["STATISTICAL_DATA"]
    meta = data["TABLE_INF"]
    survey = table.check.survey_month.replace("-", "")
    if (
        meta["@id"] != table.table_id
        or meta["STAT_NAME"]["@code"] != table.check.government_statistics_code
        or str(meta["SURVEY_DATE"]) != survey
    ):
        raise ValueError("unexpected statistical table metadata")
    areas, classes = _class_label_maps(data["CLASS_INF"])
    values = data["DATA_INF"]["VALUE"]
    if isinstance(values, dict):
        values = [values]
    if len(values) != int(data["RESULT_INF"]["TOTAL_NUMBER"]):
        raise ValueError("incomplete statistical table response")

    rows = defaultdict(list)
    for cell in values:
        code = cell["@area"]
        if code not in codes:
            raise ValueError("unexpected area code")
        raw = cell.get("$")
        if (
            not isinstance(raw, str)
            or not re.fullmatch(r"[0-9]{1,10}", raw)
            or cell.get("@annotation")
        ):
            # Missing or annotated cells stay absent, so the complete-axis check rejects them.
            continue
        axes = {
            key[1:]: value
            for key, value in cell.items()
            if re.fullmatch(r"@(?:tab|cat[0-9]{2})", key)
        }
        rows[code].append(
            {
                "source_id": table.source.id,
                "table_id": meta["@id"],
                "title": meta["TITLE"]["$"],
                "area_code": code,
                "area_label": areas[code],
                "period_code": cell["@time"],
                "category_codes": axes,
                "category_labels": {axis: classes[axis][value] for axis, value in axes.items()},
                "unit": cell["@unit"],
                "value": int(raw),
            }
        )
    return rows


def write_receipt(destination, receipt):
    payload = encode(receipt.model_dump(mode="json")) + b"\n"
    destination.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.NamedTemporaryFile(dir=destination.parent, delete=False) as stream:
        temporary = Path(stream.name)
        try:
            stream.write(payload)
            stream.flush()
            os.fsync(stream.fileno())
            stream.close()
            temporary.replace(destination)
        finally:
            temporary.unlink(missing_ok=True)


def update(recipe_path, *, app_id=None, import_dir=None, output_dir=None):
    recipe = Recipe.model_validate_json(read_snapshot(recipe_path))
    targets = {
        code: region.population for code, region in recipe.regions.items() if region.population
    }
    if not targets:
        raise ValueError("the recipe has no population tables")

    groups = defaultdict(dict)
    destinations = {}
    for code, tables in targets.items():
        files = {table.observations_file for table in tables}
        if len(files) != 1 or None in files or any(table.check is None for table in tables):
            raise ValueError(f"{code}: both verified axes must share a receipt")
        destinations[code] = (
            output_dir / f"{code}.json" if output_dir else recipe_path.parent / files.pop()
        )
        for table in tables:
            key = (
                table.table_id,
                table.period_code,
                table.dimension,
                tuple(sorted(table.categories.items())),
                tuple(sorted(table.check.labels)),
            )
            groups[key][code] = table
    if len(set(destinations.values())) != len(destinations):
        raise ValueError("municipalities must have distinct receipt paths")

    data = defaultdict(dict)
    if import_dir is None:
        if not app_id:
            raise ValueError("ESTAT_APP_ID is required when updating from the API")
        for group in groups.values():
            for codes in batched(sorted(group), 20):
                try:
                    rows = observations(group[codes[0]], codes, app_id)
                except (KeyError, TypeError, ValueError, OSError):
                    print(
                        f"{','.join(codes)}: unable to retrieve the configured statistical table",
                        file=sys.stderr,
                    )
                    continue
                for code in codes:
                    table = group[code]
                    data[code][table.table_id] = [
                        row | {"source_id": table.source.id} for row in rows.get(code, [])
                    ]
    failed = False
    for code, tables in targets.items():
        try:
            if import_dir is None:
                receipt = EStatReceipt.model_validate(
                    {
                        "schema_version": 1,
                        "municipality_code": code,
                        "retrieved_at": datetime.now(UTC),
                        "tables": data[code],
                    }
                )
            else:
                receipt = EStatReceipt.model_validate_json(
                    read_snapshot(import_dir / f"{code}.json")
                )
            verified_population(tables, code, receipt)
            write_receipt(destinations[code], receipt)
        except (OSError, ValueError):
            failed = True
            print(f"{code}: update failed; existing receipt preserved", file=sys.stderr)
        else:
            print(f"{code}: both population distributions verified")
    return 1 if failed else 0


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("recipe", type=Path)
    parser.add_argument("--import-dir", type=Path, help="directory of previously captured receipts")
    parser.add_argument(
        "--output-dir", type=Path, help="write each receipt as <municipality>.json here"
    )
    args = parser.parse_args()
    try:
        return update(
            args.recipe,
            app_id=os.environ.get("ESTAT_APP_ID"),
            import_dir=args.import_dir,
            output_dir=args.output_dir,
        )
    except (OSError, ValueError):
        print("Cannot use the population update recipe or credentials", file=sys.stderr)
        return 2


if __name__ == "__main__":
    sys.exit(main())
