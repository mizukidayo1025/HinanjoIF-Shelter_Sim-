"""Prepare small, versioned browser snapshots from explicitly selected public datasets."""

from __future__ import annotations

import csv
import hashlib
import io
import json
import math
import re
import sys
import unicodedata
from bisect import bisect_left, bisect_right
from datetime import UTC, date, datetime
from pathlib import Path
from typing import Annotated, Literal
from urllib.parse import urlencode, urlsplit
from urllib.request import Request, build_opener

from pydantic import AwareDatetime, Field, StringConstraints, TypeAdapter, model_validator

from sheltersim.region.additional_providers import (
    _contains_embedded_credentials,
    _download_json,
    _SingleHostRedirect,
    _validate_public_host,
)
from sheltersim.region.models import RegionModel, StatisticalObservation
from sheltersim.region.population import (
    age_bands_from_observations,
    household_mix_from_observations,
)

Code = Annotated[str, StringConstraints(pattern=r"^[0-9]{5}$")]
SourceId = Annotated[str, StringConstraints(pattern=r"^[A-Za-z0-9][A-Za-z0-9._:-]{0,63}$")]
Hazard = Literal["flood", "inland_flood", "tsunami", "storm_surge", "landslide", "earthquake"]
DEM_HOST = "cyberjapandata2.gsi.go.jp"
DEM_URL = f"https://{DEM_HOST}/general/dem/scripts/getelevation.php"
MAX_INPUT_BYTES = 64 * 2**20
MAX_REGIONAL_BYTES = 2 * 2**20
SOURCE_ID_ADAPTER = TypeAdapter(SourceId)


class Source(RegionModel):
    id: SourceId
    title: str = Field(min_length=1, max_length=240)
    publisher: str = Field(min_length=1, max_length=160)
    url: str = Field(pattern=r"^https://[^\s]+$", max_length=2048)
    license_note: str = Field(min_length=1, max_length=500)
    edition: str = Field(min_length=1, max_length=120)
    geographic_scope: str | None = None
    indicator: str | None = None
    scenario: str | None = None
    observed_on: date | None = None
    retrieved_on: date | None = None
    upstream_sha256: str | None = Field(default=None, pattern=r"^[a-f0-9]{64}$")

    @model_validator(mode="after")
    def public_url(self):
        parts = urlsplit(self.url)
        if (
            not parts.hostname
            or parts.username
            or parts.password
            or _contains_embedded_credentials(self.url)
        ):
            raise ValueError("source URL must be public and credential-free")
        return self


class EStatCheck(RegionModel):
    government_statistics_code: str = Field(pattern=r"^[0-9]{8}$")
    survey_month: str = Field(pattern=r"^[0-9]{4}-(0[1-9]|1[0-2])$")
    area_label: str
    applicability: str
    unit: Literal["人", "世帯"]
    labels: dict[str, str]
    category_labels: dict[str, str] = Field(default_factory=dict)
    total: str
    excluded: tuple[str, ...] = ()
    references: dict[str, int]

    @model_validator(mode="after")
    def reference_codes(self):
        if (
            self.total not in self.references
            or len(self.references) < 2
            or not set(self.references).union(self.excluded) <= self.labels.keys()
            or self.total in self.excluded
        ):
            raise ValueError("provide a total and a representative cell from the official table")
        return self


class EStatTable(RegionModel):
    source: Source
    axis: Literal["age", "household"]
    table_id: str = Field(pattern=r"^\d+$")
    area_code: str = Field(pattern=r"^\d+$")
    period_code: str = Field(pattern=r"^\d+$")
    dimension: str = Field(pattern=r"^(tab|cat\d{2})$")
    categories: dict[str, str] = Field(default_factory=dict)
    observations_file: Path | None = None
    check: EStatCheck | None = None


class EStatReceipt(RegionModel):
    schema_version: Literal[1]
    municipality_code: Code
    retrieved_at: AwareDatetime
    tables: dict[str, tuple[StatisticalObservation, ...]]


class SnapshotInput(RegionModel):
    source: Source
    file: Path | None = None
    download_url: str | None = None

    @model_validator(mode="after")
    def one_payload(self):
        if (self.file is None) == (self.download_url is None):
            raise ValueError("configure exactly one of file or download_url")
        return self

    def read(self, root: Path) -> bytes:
        if self.file is not None:
            return read_snapshot(root / self.file)
        url = self.download_url
        parts = urlsplit(url)
        host = parts.hostname or ""
        _validate_public_host(host)
        if (
            parts.scheme != "https"
            or parts.port not in (None, 443)
            or parts.username
            or parts.password
            or parts.fragment
            or _contains_embedded_credentials(url)
        ):
            raise ValueError("snapshot download URL must be credential-free HTTPS")
        opener = build_opener(_SingleHostRedirect(host))
        request = Request(url, headers={"User-Agent": "ShelterSim regional snapshot"})
        try:
            with opener.open(request, timeout=15) as response:
                return bounded_read(response)
        except OSError as error:
            raise ValueError(f"{self.source.id}: public snapshot download failed") from error


class MunicipalList(SnapshotInput):
    # Map a documented municipal CSV column to a canonical field. Match facilities
    # by an explicit GSI identifier, never by an inferred name or nearest point.
    columns: dict[
        Literal[
            "id",
            "gsi_id",
            "name",
            "address",
            "latitude",
            "longitude",
            "designation",
            "capacity",
            "gross_area_m2",
            "usable_sleeping_area_m2",
            "accessible_toilet_count",
            "water_station_count",
            "all_user_toilet",
            "elevator",
            "water_ml",
            "food_meal_units",
        ],
        str,
    ]
    shelter_values: tuple[str, ...] = ()
    encoding: Literal["utf-8-sig", "cp932"] = "utf-8-sig"
    conditions_only: bool = False


class HazardLayer(SnapshotInput):
    kind: Hazard
    category_field: str | None = None
    format: Literal["geojson", "facility_observations"] = "geojson"
    categories: dict[str, str] = Field(default_factory=dict)
    detail_field: str | None = None
    details: dict[str, str] = Field(default_factory=dict)
    coverage_file: Path | None = None


class ElevationRecipe(RegionModel):
    source: Source
    observations_file: Path | None = None
    skip_changed_locations: bool = False


class RegionRecipe(RegionModel):
    name: str = Field(min_length=1, max_length=160)
    population: tuple[EStatTable, ...] = Field(default=(), max_length=2)
    municipal: MunicipalList | None = None
    facility_conditions: tuple[MunicipalList, ...] = Field(default=(), max_length=16)
    emergency_places: SnapshotInput | None = None
    hazards: tuple[HazardLayer, ...] = Field(default=(), max_length=32)
    elevation: ElevationRecipe | None = None


class Recipe(RegionModel):
    population_recipe: Path | None = None
    regions: dict[Code, RegionRecipe] = Field(min_length=1, max_length=2000)


class FacilityValues(RegionModel):
    capacity: int | None = Field(default=None, ge=1, le=100_000)
    gross_area_m2: float | None = Field(default=None, gt=0, le=100_000, allow_inf_nan=False)
    usable_sleeping_area_m2: float | None = Field(
        default=None, gt=0, le=100_000, allow_inf_nan=False
    )
    accessible_toilet_count: int | None = Field(default=None, ge=0, le=20)
    all_user_toilet: Literal["有り", "無し"] | None = None
    elevator: Literal["有り", "無し"] | None = None
    water_station_count: int | None = Field(default=None, ge=1, le=100)
    water_ml: int | None = Field(default=None, ge=0, le=1_000_000_000)
    food_meal_units: int | None = Field(default=None, ge=0, le=1_000_000_000)


def bounded_read(stream) -> bytes:
    data = stream.read(MAX_INPUT_BYTES + 1)
    if len(data) > MAX_INPUT_BYTES:
        raise ValueError("source snapshot exceeds 64 MiB")
    return data


def read_snapshot(path: Path) -> bytes:
    with path.open("rb") as stream:
        return bounded_read(stream)


def encode(value: object) -> bytes:
    return json.dumps(
        value, sort_keys=True, ensure_ascii=False, separators=(",", ":"), allow_nan=False
    ).encode("utf-8")


def add_source(sources: dict, source: Source, content_hash: str, **details) -> None:
    record = (
        source.model_dump(mode="json", exclude_none=True)
        | {
            "content_sha256": content_hash,
            "source_kind": "official",
        }
        | details
    )
    existing = sources.setdefault(source.id, record)
    if existing != record:
        raise ValueError(f"conflicting definitions for {source.id}")


def population_data(
    table: EStatTable, code: str, root: Path, sources: dict, receipt: EStatReceipt | None = None
) -> dict:
    if table.area_code != code:
        raise ValueError(f"{code}: e-Stat area code must identify the configured municipality")
    if receipt is not None:
        if receipt.municipality_code != code or table.table_id not in receipt.tables:
            raise ValueError(f"{code}: population receipt does not match the recipe")
        rows = [row.model_dump(mode="json") for row in receipt.tables[table.table_id]]
        digest = hashlib.sha256(
            encode(sorted(rows, key=lambda row: row["category_codes"].get(table.dimension, "")))
        ).hexdigest()
    elif table.observations_file is not None and table.check is None:
        raw = read_snapshot(root / table.observations_file)
        rows = json.loads(raw)
        digest = hashlib.sha256(raw).hexdigest()
    else:
        raise ValueError(f"{code}: validated population observations are required")
    if not isinstance(rows, (list, tuple)) or not 1 <= len(rows) <= 1000:
        raise ValueError(f"{code}: e-Stat returned no usable rows or exceeded the limit")
    observations = tuple(
        StatisticalObservation.model_validate(dict(row) | {"source_id": table.source.id})
        for row in rows
    )
    if any(
        row.table_id != table.table_id
        or row.area_code != table.area_code
        or row.period_code != table.period_code
        or any(row.category_codes.get(key) != value for key, value in table.categories.items())
        for row in observations
    ):
        raise ValueError(f"{code}: e-Stat table, area, period or category differs from the recipe")
    details = {}
    if table.check is not None:
        check = table.check
        by_code = {row.category_codes.get(table.dimension): row for row in observations}
        if (
            len(by_code) != len(observations)
            or by_code.keys() != check.labels.keys()
            or any(
                row.area_label != check.area_label
                or row.unit != check.unit
                or row.category_labels.get(table.dimension) != check.labels[key]
                or row.category_codes.keys() != set(table.categories) | {table.dimension}
                or any(
                    row.category_labels.get(axis) != label
                    for axis, label in check.category_labels.items()
                )
                or not 0 <= row.value <= 1_000_000_000
                or not row.value.is_integer()
                for key, row in by_code.items()
            )
        ):
            raise ValueError(f"{code}: e-Stat classes, municipality, units or counts differ")
        if any(by_code[key].value != value for key, value in check.references.items()):
            raise ValueError(f"{code}: e-Stat official reference cells differ")
        parts = tuple(row for key, row in sorted(by_code.items()) if key != check.total)
        if sum(row.value for row in parts) != by_code[check.total].value:
            raise ValueError(f"{code}: e-Stat classes do not reconcile to the published total")
        observations = tuple(
            row for row in parts if row.category_codes[table.dimension] not in check.excluded
        )
        details = {
            "axis": table.axis,
            "government_statistics_code": check.government_statistics_code,
            "survey_month": check.survey_month,
            "retrieved_at": receipt.retrieved_at.isoformat(),
            "applicability": check.applicability,
            "dimension": table.dimension,
            "categories": table.categories,
            "category_labels": check.category_labels,
            "excluded_classes": {key: check.labels[key] for key in check.excluded},
        }
    add_source(
        sources,
        table.source,
        digest,
        table_id=table.table_id,
        area_code=table.area_code,
        period_code=table.period_code,
        **details,
    )
    if table.axis == "age":
        bands = age_bands_from_observations(observations, dimension_id=table.dimension)
        if bands:
            return {"age_bands": [band.model_dump(mode="json") for band in bands]}
    else:
        mix = household_mix_from_observations(observations, dimension_id=table.dimension)
        if mix:
            return {"household_mix": mix.model_dump(mode="json")}
    raise ValueError(f"{code}: e-Stat {table.axis} axis is ambiguous or empty")


def coordinate(latitude, longitude) -> tuple[float, float] | None:
    try:
        lat, lon = float(latitude), float(longitude)
    except (ValueError, TypeError):
        return None
    return (lon, lat) if -90 <= lat <= 90 and -180 <= lon <= 180 else None


def canonical_address(address: str | None) -> str:
    return "".join(unicodedata.normalize("NFKC", address or "").split())


def emergency_places(
    config: SnapshotInput, root: Path, code: str, candidates: dict, sources: dict
) -> list:
    raw = config.read(root)
    reader = csv.DictReader(io.StringIO(raw.decode("utf-8-sig"), newline=""), strict=True)
    columns = {
        "共通ID",
        "施設・場所名",
        "住所",
        "緯度",
        "経度",
        "指定避難所との住所同一",
        "都道府県名及び市町村名",
    }
    if not columns <= set(reader.fieldnames or ()):
        raise ValueError("GSI emergency-place CSV lacks required columns")
    results = {}
    for row in reader:
        native_id = row["共通ID"].strip()
        if not re.fullmatch(rf"E{code}[0-9]{{5}}20[0-9A-Za-z]", native_id):
            continue
        location = coordinate(row["緯度"], row["経度"])
        place_id = f"GSI-{native_id}"
        name, address = row["施設・場所名"].strip(), row["住所"].strip()
        if not name or not location:
            continue
        colocated = row["指定避難所との住所同一"].strip() == "1"
        matches = [
            item
            for item in candidates.values()
            if colocated
            and address
            and canonical_address(address) == canonical_address(item.get("address"))
            and item.get("name") == name
            and (point := coordinate(item["latitude"], item["longitude"])) is not None
            and math.dist(location, point) <= 0.0001
        ]
        if len(matches) == 1:
            matches[0].setdefault("emergency_ids", []).append(place_id)
        place = {
            "id": place_id,
            "name": name,
            "address": address or None,
            "longitude": location[0],
            "latitude": location[1],
            "same_address_reported": colocated,
            "designation_hazards": [
                hazard
                for hazard in (
                    "洪水",
                    "崖崩れ、土石流及び地滑り",
                    "高潮",
                    "地震",
                    "津波",
                    "大規模な火事",
                    "内水氾濫",
                    "火山現象",
                )
                if row.get(hazard, "").strip() == "1"
            ],
            "source_id": config.source.id,
            "shelter_id": matches[0]["id"] if len(matches) == 1 else None,
        }
        if results.setdefault(place_id, place) != place:
            raise ValueError(f"{place_id}: conflicting emergency-place records")
    for item in candidates.values():
        if "emergency_ids" in item:
            item["emergency_ids"] = sorted(set(item["emergency_ids"]))
    add_source(sources, config.source, hashlib.sha256(raw).hexdigest())
    return list(results.values())


def municipal_facilities(
    config: MunicipalList, root: Path, candidates: dict, sources: dict
) -> None:
    asset = config.read(root)
    reader = csv.DictReader(io.StringIO(asset.decode(config.encoding), newline=""))
    if not reader.fieldnames or not config.columns.keys() >= {"id", "name"}:
        raise ValueError("municipal CSV requires id and name mappings")
    if not set(config.columns.values()) <= set(reader.fieldnames):
        raise ValueError("municipal CSV is missing a mapped column")
    add_source(sources, config.source, hashlib.sha256(asset).hexdigest())
    seen = set()
    for row in reader:
        mapped = {name: (row[column] or "").strip() for name, column in config.columns.items()}
        native_id = SOURCE_ID_ADAPTER.validate_python(mapped["id"])
        gsi_id = mapped.get("gsi_id")
        place = coordinate(mapped.get("latitude"), mapped.get("longitude"))
        if bool(mapped.get("latitude") or mapped.get("longitude")) and place is None:
            raise ValueError("municipal coordinates must be valid WGS84 longitude and latitude")
        if gsi_id:
            facility_id = f"GSI-{gsi_id.removeprefix('GSI-')}"
            if facility_id not in candidates:
                raise ValueError(f"municipal CSV names an unknown GSI facility: {facility_id}")
            facility = candidates[facility_id]
            if config.conditions_only and (
                (mapped.get("name") and mapped["name"] != facility["name"])
                or (
                    mapped.get("address")
                    and canonical_address(mapped["address"])
                    != canonical_address(facility.get("address"))
                )
            ):
                raise ValueError(
                    f"{facility_id}: facility conditions conflict "
                    "with the registered name or address"
                )
            if place is not None:
                old = coordinate(facility["latitude"], facility["longitude"])
                if old is not None and math.dist(old, place) > 0.0001:
                    raise ValueError(f"municipal and GSI coordinates conflict for {facility_id}")
                if not config.conditions_only:
                    facility["longitude"], facility["latitude"] = place
                    facility["coordinate_source_id"] = config.source.id
                elif old is None:
                    raise ValueError(
                        f"{facility_id}: conditions cannot establish the facility point"
                    )
        elif config.conditions_only:
            facility_id = f"MUNI-{native_id}"
            if facility_id not in candidates:
                # Rows without a crosswalk must match the same name, full address and point.
                matches = [
                    key
                    for key, item in candidates.items()
                    if mapped.get("name") == item.get("name")
                    and mapped.get("address")
                    and canonical_address(mapped["address"])
                    == canonical_address(item.get("address"))
                    and place is not None
                    and (old := coordinate(item["latitude"], item["longitude"])) is not None
                    and math.dist(old, place) <= 0.0001
                ]
                if len(matches) != 1:
                    raise ValueError(
                        f"{native_id}: facility conditions lack a unique verified match"
                    )
                facility_id = matches[0]
            facility = candidates[facility_id]
            if (
                place is not None
                and coordinate(facility["latitude"], facility["longitude"]) != place
            ):
                old = coordinate(facility["latitude"], facility["longitude"])
                if old is None or math.dist(old, place) > 0.0001:
                    raise ValueError(
                        f"{facility_id}: facility conditions conflict with the registered point"
                    )
        else:
            if not mapped["name"] or mapped.get("designation") not in config.shelter_values:
                continue
            facility_id = f"MUNI-{native_id}"
            facility = {
                "id": facility_id,
                "name": mapped["name"],
                "address": mapped.get("address"),
                "longitude": place[0] if place else None,
                "latitude": place[1] if place else None,
                "source_id": config.source.id,
                "coordinate_source_id": config.source.id,
            }
            candidates[facility_id] = facility
        if facility_id in seen:
            raise ValueError(f"municipal CSV repeats {facility_id}")
        seen.add(facility_id)
        values = FacilityValues.model_validate(
            {name: mapped[name] for name in FacilityValues.model_fields if mapped.get(name)}
        )
        declared = values.model_dump(exclude_none=True)
        existing = facility.setdefault("values", {})
        if existing.keys() & declared.keys():
            raise ValueError(f"{facility_id}: duplicate published facility conditions")
        existing.update(declared)
        if declared:
            facility.setdefault("values_source_id", config.source.id)
            facility.setdefault("value_sources", {}).update(
                {key: config.source.id for key in declared}
            )


def _ring_contains(point: tuple[float, float], ring: list[tuple[float, float]]) -> int:
    """Return 0 outside, 1 inside or 2 on the boundary."""
    x, y = point
    inside = False
    for (ax, ay), (bx, by) in zip(ring, ring[1:]):
        if min(ax, bx) <= x <= max(ax, bx) and min(ay, by) <= y <= max(ay, by):
            if abs((x - ax) * (by - ay) - (y - ay) * (bx - ax)) <= 1e-12:
                return 2
        if (ay > y) != (by > y) and x < (bx - ax) * (y - ay) / (by - ay) + ax:
            inside = not inside
    return int(inside)


def polygons(geometry: dict) -> list:
    if geometry.get("type") not in {"Polygon", "MultiPolygon"}:
        raise ValueError("hazard features must be Polygon or MultiPolygon")
    parts = geometry["coordinates"]
    if geometry["type"] == "Polygon":
        parts = [parts]
    result = []
    for part in parts:
        rings = [[coordinate(y, x) for x, y, *_ in ring] for ring in part]
        if not rings or any(len(ring) < 4 or None in ring or ring[0] != ring[-1] for ring in rings):
            raise ValueError("hazard rings must be closed WGS84 polygons")
        outer = rings[0]
        xs, ys = zip(*outer, strict=True)
        result.append(((min(xs), min(ys), max(xs), max(ys)), rings))
    return result


def point_in_polygon(point, rings) -> int:
    outer, *holes = rings
    result = _ring_contains(point, outer)
    if not result:
        return 0
    hole_results = [_ring_contains(point, ring) for ring in holes]
    if 1 in hole_results:
        return 0
    return 2 if 2 in hole_results else result


def hazard_features(raw: bytes) -> list:
    document = json.loads(raw)
    if document.get("type") != "FeatureCollection" or "crs" in document:
        raise ValueError("hazard data must be a WGS84 GeoJSON FeatureCollection without CRS")
    return document["features"]


class HazardPoint(RegionModel):
    latitude: float = Field(ge=-90, le=90, allow_inf_nan=False)
    longitude: float = Field(ge=-180, le=180, allow_inf_nan=False)
    status: Literal[
        "intersects", "boundary", "no_intersection", "outside_coverage", "coverage_unknown"
    ]
    categories: tuple[str, ...] = Field(max_length=32)


class HazardReceipt(RegionModel):
    schema_version: Literal[1]
    municipality_code: Code
    kind: Hazard
    source_id: SourceId
    content_sha256: str = Field(pattern=r"^[a-f0-9]{64}$")
    coverage_sha256: str | None = Field(default=None, pattern=r"^[a-f0-9]{64}$")
    observations: dict[SourceId, HazardPoint] = Field(max_length=500)


def hazard_receipt_rows(
    raw: bytes, config: HazardLayer, code: str, candidates: dict, sources: dict
) -> list:
    receipt = HazardReceipt.model_validate_json(raw)
    if (receipt.municipality_code, receipt.kind, receipt.source_id) != (
        code,
        config.kind,
        config.source.id,
    ):
        raise ValueError("hazard receipt scope does not match the configured layer")
    details = {"point_receipt_sha256": hashlib.sha256(raw).hexdigest()}
    if receipt.coverage_sha256 is not None:
        details["coverage_sha256"] = receipt.coverage_sha256
    add_source(sources, config.source, receipt.content_sha256, **details)
    result = []
    for key, candidate in candidates.items():
        saved = receipt.observations.get(key)
        status, categories = "unverified", ()
        if saved is not None:
            if (
                bool(saved.categories) != (saved.status in {"intersects", "boundary"})
                or any(not label.strip() or len(label) > 320 for label in saved.categories)
                or (
                    saved.status in {"no_intersection", "outside_coverage"}
                    and receipt.coverage_sha256 is None
                )
            ):
                raise ValueError(f"{key}: invalid hazard observation")
            if coordinate(candidate["latitude"], candidate["longitude"]) == (
                saved.longitude,
                saved.latitude,
            ):
                status, categories = saved.status, saved.categories
        result.append(
            {
                "facility_id": key,
                "source_id": config.source.id,
                "kind": config.kind,
                "status": status,
                "categories": list(categories),
            }
        )
    return result


def hazard_data(
    config: HazardLayer, root: Path, candidates: dict, sources: dict, code: str
) -> list[dict]:
    raw = config.read(root)
    if config.format == "facility_observations":
        return hazard_receipt_rows(raw, config, code, candidates, sources)
    if config.category_field is None:
        raise ValueError("GeoJSON hazard layers need a category field")
    features = hazard_features(raw)
    coverage = None
    details = {}
    if config.coverage_file is not None:
        coverage_raw = read_snapshot(root / config.coverage_file)
        coverage = [
            bounds_rings
            for feature in hazard_features(coverage_raw)
            for bounds_rings in polygons(feature["geometry"])
        ]
        if not coverage:
            raise ValueError("configured hazard coverage is empty")
        details["coverage_sha256"] = hashlib.sha256(coverage_raw).hexdigest()
    if not features and coverage is None:
        raise ValueError("empty hazard data require verified coverage")
    add_source(sources, config.source, hashlib.sha256(raw).hexdigest(), **details)
    points = sorted(
        (place, key)
        for key, item in candidates.items()
        if (place := coordinate(item["latitude"], item["longitude"])) is not None
    )
    longitudes = [point[0][0] for point in points]
    hits: dict[str, dict[str, int]] = {}
    for feature in features:
        category = feature["properties"].get(config.category_field)
        if (
            not isinstance(category, (str, int, float))
            or isinstance(category, bool)
            or not str(category).strip()
            or len(str(category)) > 160
        ):
            raise ValueError(f"{config.source.id}: feature lacks a valid hazard category")
        raw_category = str(category).strip()
        if config.categories and raw_category not in config.categories:
            raise ValueError(f"{config.source.id}: hazard category is not in the configured legend")
        legend = config.categories.get(raw_category, raw_category)
        if not legend.strip() or len(legend) > 160:
            raise ValueError(f"{config.source.id}: invalid hazard legend label")
        if config.detail_field:
            detail = str(feature["properties"].get(config.detail_field, "")).strip()
            if detail not in config.details:
                raise ValueError(f"{config.source.id}: unknown hazard classification")
            legend = f"{legend}・{config.details[detail]}"
        for (left, bottom, right, top), rings in polygons(feature["geometry"]):
            for point, key in points[
                bisect_left(longitudes, left) : bisect_right(longitudes, right)
            ]:
                if bottom <= point[1] <= top and (result := point_in_polygon(point, rings)):
                    classified = hits.setdefault(key, {})
                    classified[legend] = min(result, classified.get(legend, result))

    def status(point, classified):
        if classified:
            return (
                "boundary" if all(result == 2 for result in classified.values()) else "intersects"
            )
        if coverage is None:
            return "coverage_unknown"
        return (
            "no_intersection"
            if any(
                left <= point[0] <= right
                and bottom <= point[1] <= top
                and point_in_polygon(point, rings)
                for (left, bottom, right, top), rings in coverage
            )
            else "outside_coverage"
        )

    rows = []
    for key, item in candidates.items():
        point = coordinate(item["latitude"], item["longitude"])
        classified = hits.get(key, {})
        rows.append(
            {
                "facility_id": key,
                "source_id": config.source.id,
                "kind": config.kind,
                "categories": sorted(classified),
                "status": status(point, classified) if point else "unverified",
            }
        )
    return rows


def elevation_data(config: ElevationRecipe, root: Path, candidates: dict, sources: dict) -> dict:
    source = config.source
    offline = (
        None
        if config.observations_file is None
        else json.loads(read_snapshot(root / config.observations_file))
    )
    results = {}
    for key, item in sorted(candidates.items()):
        point = coordinate(item["latitude"], item["longitude"])
        if point is None:
            continue
        if offline is not None:
            observation = offline.get(key)
            if observation is None:
                continue
            if coordinate(observation.get("latitude"), observation.get("longitude")) != point:
                if config.skip_changed_locations:
                    continue
                raise ValueError(f"{key}: elevation snapshot is for a different coordinate")
        else:
            query = urlencode({"lon": point[0], "lat": point[1], "outtype": "JSON"})
            response = _download_json(f"{DEM_URL}?{query}", (DEM_HOST,))
            if response.stale_cache_fallback:
                raise ValueError(f"{key}: GSI returned only a stale cached elevation")
            observation = response.document
        elevation = observation.get("elevation")
        if elevation == "-----":
            continue
        if (
            not isinstance(elevation, (int, float))
            or isinstance(elevation, bool)
            or not math.isfinite(elevation)
            or not -200 <= elevation <= 4000
        ):
            raise ValueError("GSI elevation response does not contain a valid elevation in metres")
        results[key] = {
            "metres": elevation,
            "resolution": str(observation["hsrc"])[:40] if observation.get("hsrc") else None,
            "source_id": source.id,
        }
    add_source(sources, source, hashlib.sha256(encode(results)).hexdigest())
    return results


def verified_population(
    tables: tuple[EStatTable, ...], code: str, receipt: EStatReceipt
) -> tuple[dict, dict]:
    """Validate the complete municipality before any source or weight can be applied."""
    if (
        {table.axis for table in tables} != {"age", "household"}
        or {table.table_id for table in tables} != receipt.tables.keys()
        or any(table.check is None for table in tables)
    ):
        raise ValueError(f"{code}: a verified receipt must contain both configured tables")
    sources: dict = {}
    population: dict = {}
    for table in tables:
        population.update(population_data(table, code, Path("."), sources, receipt))
    return population, sources


def population_for_region(region: RegionRecipe, code: str, root: Path) -> tuple[dict, dict]:
    if any(table.check is not None for table in region.population):
        try:
            files = {table.observations_file for table in region.population}
            if len(files) != 1 or None in files:
                raise ValueError("both axes must use the same municipality receipt")
            receipt = EStatReceipt.model_validate_json(read_snapshot(root / files.pop()))
            return verified_population(region.population, code, receipt)
        except (OSError, ValueError):
            print(
                f"{code}: verified population unavailable; using synthetic defaults",
                file=sys.stderr,
            )
            return {}, {}

    sources: dict = {}
    population: dict = {}
    for table in region.population:
        values = population_data(table, code, root, sources)
        if population.keys() & values.keys():
            raise ValueError(f"{code}: duplicate population axis")
        population.update(values)
    return population, sources


def prepare_open_data(recipe_path: Path, shelters: dict) -> dict:
    """Build all configured municipalities before writing any public assets."""
    recipe = Recipe.model_validate_json(read_snapshot(recipe_path))
    population_regions = {}
    population_root = recipe_path.parent
    if recipe.population_recipe is not None:
        population_path = recipe_path.parent / recipe.population_recipe
        population_recipe = Recipe.model_validate_json(read_snapshot(population_path))
        if population_recipe.population_recipe is not None:
            raise ValueError("a population recipe cannot include another recipe")
        population_regions = population_recipe.regions
        population_root = population_path.parent
    output = {}
    retrieved_at = datetime.now(UTC).isoformat()
    for code in sorted(recipe.regions.keys() | population_regions.keys()):
        fallback_recipe = population_regions.get(code)
        region = recipe.regions.get(code, fallback_recipe)
        if fallback_recipe is not None and region.name != fallback_recipe.name:
            raise ValueError(f"{code}: regional name differs from the population recipe")
        if fallback_recipe is not None and not region.population:
            population, sources = population_for_region(fallback_recipe, code, population_root)
        elif code not in recipe.regions:
            population, sources = population_for_region(region, code, population_root)
        else:
            population, sources = population_for_region(region, code, recipe_path.parent)
        base = shelters["rows"].get(code, {})
        rows = [dict(zip(base["columns"], row, strict=True)) for row in base.get("rows", [])]
        candidates = {}
        for row in reversed(rows):
            facility_id = f"GSI-{row['共通ID']}"
            point = coordinate(row.get("緯度"), row.get("経度"))
            candidates[facility_id] = {
                "id": facility_id,
                "name": row.get("施設・場所名"),
                "address": row.get("住所"),
                "latitude": point[1] if point else None,
                "longitude": point[0] if point else None,
            }
        if region.municipal:
            municipal_facilities(region.municipal, recipe_path.parent, candidates, sources)
        for facilities in region.facility_conditions:
            municipal_facilities(
                facilities.model_copy(update={"conditions_only": True}),
                recipe_path.parent,
                candidates,
                sources,
            )
        emergency = (
            emergency_places(region.emergency_places, recipe_path.parent, code, candidates, sources)
            if region.emergency_places
            else []
        )
        selected = {
            key: item
            for key, item in candidates.items()
            if any(
                item.get(field)
                for field in (
                    "source_id",
                    "values_source_id",
                    "coordinate_source_id",
                    "emergency_ids",
                )
            )
        }
        hazards: dict[str, list] = {}
        for layer in region.hazards:
            hazards.setdefault(layer.kind, []).extend(
                hazard_data(layer, recipe_path.parent, candidates, sources, code)
            )
        elevation = (
            elevation_data(region.elevation, recipe_path.parent, candidates, sources)
            if region.elevation
            else {}
        )
        content = {
            "municipality_code": code,
            "name": region.name,
            "sources": sources,
            "shelter_sha256": shelters["index"]["sha256"],
            "population": population,
            "facilities": selected,
            "emergency_places": emergency,
            "emergency_register": (
                {"source_id": region.emergency_places.source.id, "count": len(emergency)}
                if region.emergency_places
                else None
            ),
            "hazards": hazards,
            "elevation": elevation,
        }
        payload = encode(content)
        if len(payload) > MAX_REGIONAL_BYTES:
            raise ValueError(f"{code}: combined regional snapshot exceeds 2 MiB")
        version = hashlib.sha256(payload).hexdigest()
        output[code] = content | {
            "schema_version": 1,
            "version": version,
            "retrieved_at": retrieved_at,
        }
    return output
