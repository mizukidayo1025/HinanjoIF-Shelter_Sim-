from __future__ import annotations

import json
from pathlib import Path

import pytest
from support.core_research import shelter_index, shelter_rows

from sheltersim.region.open_data import (
    EStatReceipt,
    Recipe,
    population_for_region,
    prepare_open_data,
    verified_population,
)


def source(identifier):
    return {
        "id": identifier,
        "title": "Synthetic source",
        "publisher": "Test",
        "url": "https://example.org/open",
        "edition": "fixture-v1",
        "license_note": "Synthetic test data",
    }


def test_builds_scoped_public_snapshots_with_observed_inputs(tmp_path):
    from support.core_research import SHELTER_CSV

    shelter_id = "GSI-E1310700001111"
    csv = tmp_path / "facilities.csv"
    csv.write_text(
        "id,gsi,name,capacity,space,water,food\n"
        "test,E1310700001111,合成第一小学校,80,750,12500,52\n",
        encoding="utf-8",
    )
    bands = tmp_path / "age.json"
    bands.write_text(
        json.dumps(
            [
                {
                    "area_code": "13107",
                    "period_code": "2020",
                    "table_id": "123",
                    "title": "Test",
                    "category_labels": {"cat01": "65～69歳"},
                    "category_codes": {"cat01": "A"},
                    "value": 120,
                    "unit": "人",
                },
            ]
        ),
        encoding="utf-8",
    )
    geometry = {
        "type": "Polygon",
        "coordinates": [
            [[139.79, 35.70], [139.81, 35.70], [139.81, 35.72], [139.79, 35.72], [139.79, 35.70]]
        ],
    }
    hazard_file = tmp_path / "hazard.json"
    hazard_file.write_text(
        json.dumps(
            {
                "type": "FeatureCollection",
                "features": [
                    {"type": "Feature", "properties": {"category": "C1"}, "geometry": geometry},
                ],
            }
        ),
        encoding="utf-8",
    )
    altitude = tmp_path / "dem.json"
    altitude.write_text(
        json.dumps({shelter_id: {"latitude": 35.71, "longitude": 139.80, "elevation": 4.5}}),
        encoding="utf-8",
    )
    recipe = tmp_path / "recipe.json"
    spec = {
        "regions": {
            "13107": {
                "name": "東京都墨田区",
                "population": [
                    {
                        "source": source("TEST-AGE"),
                        "axis": "age",
                        "table_id": "123",
                        "area_code": "13107",
                        "period_code": "2020",
                        "dimension": "cat01",
                        "observations_file": bands.name,
                    }
                ],
                "municipal": {
                    "source": source("TEST-CITY"),
                    "file": csv.name,
                    "columns": {
                        "id": "id",
                        "gsi_id": "gsi",
                        "name": "name",
                        "capacity": "capacity",
                        "gross_area_m2": "space",
                        "water_ml": "water",
                        "food_meal_units": "food",
                    },
                },
                "hazards": [
                    {
                        "source": source(f"TEST-{kind}"),
                        "kind": kind,
                        "file": hazard_file.name,
                        "category_field": "category",
                    }
                    for kind in ("flood", "tsunami", "landslide", "earthquake")
                ],
                "elevation": {"source": source("TEST-DEM"), "observations_file": altitude.name},
            }
        }
    }
    recipe.write_text(json.dumps(spec), encoding="utf-8")
    shelters = {"index": shelter_index(SHELTER_CSV), "rows": shelter_rows(SHELTER_CSV)}
    project = prepare_open_data(recipe, shelters)["13107"]
    assert project["facilities"][shelter_id]["values"] == {
        "capacity": 80,
        "gross_area_m2": 750,
        "water_ml": 12500,
        "food_meal_units": 52,
    }
    assert project["population"]["age_bands"][0]["population_count"] == 120
    assert project["elevation"][shelter_id]["metres"] == 4.5
    assert {
        kind
        for kind, entries in project["hazards"].items()
        if any(row["facility_id"] == shelter_id and row["categories"] == ["C1"] for row in entries)
    } == {"flood", "tsunami", "landslide", "earthquake"}
    assert all(len(entry["content_sha256"]) == 64 for entry in project["sources"].values())
    assert prepare_open_data(recipe, shelters)["13107"]["version"] == project["version"]
    spec["regions"]["13107"]["population"][0]["period_code"] = "2025"
    recipe.write_text(json.dumps(spec), encoding="utf-8")
    with pytest.raises(ValueError, match="differs from the recipe"):
        prepare_open_data(recipe, shelters)


CENSUS_RECIPE = Path(__file__).resolve().parents[3] / "deploy/region-data/census-2020.json"


@pytest.fixture
def census():
    recipe = Recipe.model_validate_json(CENSUS_RECIPE.read_bytes())
    region = recipe.regions["13107"]
    receipt = CENSUS_RECIPE.parent / region.population[0].observations_file
    return region, json.loads(receipt.read_bytes())


def test_reviewed_census_normalizes_both_axes(census):
    region, data = census
    population, sources = verified_population(
        region.population, "13107", EStatReceipt.model_validate(data)
    )
    bands = population["age_bands"]
    assert (bands[0]["population_count"], bands[-1]["age_max"]) == (10445, 120)
    assert sum(band["population_count"] for band in bands) == 272085 - 319
    assert population["household_mix"]["size_weights"]["1"] == 75960
    assert population["household_mix"]["size_weights"]["10"] == 16
    assert sum(population["household_mix"]["size_weights"].values()) == 145609
    assert {source["survey_month"] for source in sources.values()} == {"2020-10"}
    assert {source["government_statistics_code"] for source in sources.values()} == {"00200521"}


@pytest.mark.parametrize(
    "fault", ["area", "area_label", "unit", "period", "class", "missing", "total"]
)
def test_reviewed_census_rejects_mismatched_or_incomplete_observations(census, fault):
    region, data = census
    rows = data["tables"]["0003445097"]
    match fault:
        case "area":
            rows[0]["area_code"] = "14100"
        case "area_label":
            rows[0]["area_label"] = "横浜市"
        case "unit":
            rows[0]["unit"] = "世帯"
        case "period":
            rows[0]["period_code"] = "2015000000"
        case "class":
            rows[1]["category_codes"]["cat02"] = "1"
        case "missing":
            rows.pop(4)
        case "total":
            rows[4]["value"] += 1
    with pytest.raises(ValueError):
        verified_population(region.population, "13107", EStatReceipt.model_validate(data))


def test_missing_or_invalid_receipt_leaves_both_axes_at_defaults(tmp_path, census):
    region, data = census
    assert population_for_region(region, "13107", tmp_path) == ({}, {})
    path = tmp_path / region.population[0].observations_file
    path.parent.mkdir()
    del data["tables"]["0003445278"]
    path.write_text(json.dumps(data), encoding="utf-8")
    assert population_for_region(region, "13107", tmp_path) == ({}, {})


def test_coverage_is_independent_from_hazard_polygons(tmp_path):
    from sheltersim.region.open_data import HazardLayer, hazard_data

    def polygon(left, right):
        return {
            "type": "Feature",
            "properties": {"level": 2, "phenomenon": 1},
            "geometry": {
                "type": "Polygon",
                "coordinates": [[[left, 0], [right, 0], [right, 4], [left, 4], [left, 0]]],
            },
        }

    for file, features in (("hazard", [polygon(1, 3)]), ("coverage", [polygon(0, 4)])):
        (tmp_path / f"{file}.json").write_text(
            json.dumps({"type": "FeatureCollection", "features": features}), encoding="utf-8"
        )
    config = HazardLayer.model_validate(
        {
            "source": source("TEST-LANDSLIDE"),
            "kind": "landslide",
            "file": "hazard.json",
            "category_field": "level",
            "categories": {"2": "特別警戒区域"},
            "detail_field": "phenomenon",
            "details": {"1": "急傾斜地の崩壊"},
            "coverage_file": "coverage.json",
        }
    )
    points = {
        key: {"longitude": lng, "latitude": 2}
        for key, lng in [
            ("inside", 2),
            ("edge", 3),
            ("clear", 3.5),
            ("outside", 5),
            ("unknown", None),
        ]
    }
    rows = hazard_data(config, tmp_path, points, {}, "13107")
    assert {row["facility_id"]: row["status"] for row in rows} == {
        "inside": "intersects",
        "edge": "boundary",
        "clear": "no_intersection",
        "outside": "outside_coverage",
        "unknown": "unverified",
    }
    assert rows[0]["categories"] == ["特別警戒区域・急傾斜地の崩壊"]
    rows = hazard_data(
        config.model_copy(update={"coverage_file": None}), tmp_path, points, {}, "13107"
    )
    assert rows[2]["status"] == "coverage_unknown"


def test_municipal_conditions_need_a_unique_verified_crosswalk(tmp_path):
    from sheltersim.region.open_data import MunicipalList, municipal_facilities

    (tmp_path / "facility.csv").write_text(
        "id,name,address,lat,lon,water,food,stations\nofficial,防災館,住所1,35.7,139.8,,100,2\n",
        encoding="utf-8",
    )
    town = MunicipalList.model_validate(
        {
            "source": source("TEST-TOWN-INVENTORY"),
            "file": "facility.csv",
            "conditions_only": True,
            "columns": {
                "id": "id",
                "name": "name",
                "address": "address",
                "latitude": "lat",
                "longitude": "lon",
                "water_ml": "water",
                "food_meal_units": "food",
                "water_station_count": "stations",
            },
        }
    )
    match = {"name": "防災館", "address": "住所1", "latitude": 35.7, "longitude": 139.8}
    with pytest.raises(ValueError, match="unique verified match"):
        municipal_facilities(town, tmp_path, {"A": match.copy(), "B": match.copy()}, {})
    candidates = {"A": match.copy(), "B": match | {"address": "住所2"}}
    municipal_facilities(town, tmp_path, candidates, {})
    assert candidates["A"]["values"] == {"food_meal_units": 100, "water_station_count": 2}
    assert candidates["A"]["value_sources"]["food_meal_units"] == "TEST-TOWN-INVENTORY"
    assert "values" not in candidates["B"]
    (tmp_path / "facility.csv").write_text(
        "id,name,address,lat,lon,water,food,stations\nA,防災館,旧住所,35.7,139.8,,100,2\n",
        encoding="utf-8",
    )
    crosswalk = town.model_copy(update={"columns": town.columns | {"gsi_id": "id"}})
    with pytest.raises(ValueError, match="conflict with the registered name or address"):
        municipal_facilities(crosswalk, tmp_path, {"GSI-A": match.copy()}, {})



def test_point_receipt_does_not_follow_an_id_when_its_location_changes(tmp_path):
    from sheltersim.region.open_data import HazardLayer, hazard_data

    layer = HazardLayer.model_validate(
        {
            "kind": "flood",
            "source": source("TEST-HASH"),
            "format": "facility_observations",
            "file": "receipt.json",
        }
    )
    (tmp_path / "receipt.json").write_text(
        json.dumps(
            {
                "schema_version": 1,
                "municipality_code": "13107",
                "kind": "flood",
                "source_id": "TEST-HASH",
                "content_sha256": "a" * 64,
                "observations": {
                    "GSI-A": {
                        "longitude": 139.8,
                        "latitude": 35.7,
                        "status": "intersects",
                        "categories": ["1 m"],
                    },
                },
            }
        ),
        encoding="utf-8",
    )
    sources = {}
    [row] = hazard_data(
        layer, tmp_path, {"GSI-A": {"longitude": 139.81, "latitude": 35.7}}, sources, "13107"
    )
    assert row["status"] == "unverified"
    assert row["categories"] == []
    assert sources["TEST-HASH"]["content_sha256"] == "a" * 64
    assert len(sources["TEST-HASH"]["point_receipt_sha256"]) == 64


def test_dem_missing_value_and_changed_point_stay_unconfirmed(tmp_path):
    from sheltersim.region.open_data import ElevationRecipe, elevation_data

    records = {
        "GSI-A": {"latitude": 35.7, "longitude": 139.8, "elevation": "-----"},
        "GSI-B": {"latitude": 35.7, "longitude": 139.8, "elevation": 2},
        "GSI-C": {"latitude": 35.7, "longitude": 139.8, "elevation": -0.4},
    }
    (tmp_path / "dem.json").write_text(json.dumps(records), encoding="utf-8")
    recipe = ElevationRecipe.model_validate(
        {
            "source": source("TEST-DEM"),
            "observations_file": "dem.json",
            "skip_changed_locations": True,
        }
    )
    points = {key: {"latitude": 35.7, "longitude": 139.8} for key in records}
    points["GSI-B"]["longitude"] = 139.81
    assert elevation_data(recipe, tmp_path, points, {}) == {
        "GSI-C": {"metres": -0.4, "resolution": None, "source_id": "TEST-DEM"}
    }


def test_tokyo_mesh_matches_official_diagram(monkeypatch):
    import importlib

    monkeypatch.syspath_prepend(str(CENSUS_RECIPE.parents[2] / "scripts"))
    mesh_code = importlib.import_module("prepare_tokyo_intensity").mesh_code
    # Tokyo's diagram example: third mesh 53394525, row 14 and column 08.
    assert mesh_code("35.689375", "139.6928125") == "533945251408"
    assert mesh_code("35.718654", "139.811318") == "533946640418"
