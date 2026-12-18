"""Prepare small, versioned browser snapshots from explicitly selected public datasets."""

from __future__ import annotations

import csv
import hashlib
import io
import json
import math
import sys
from bisect import bisect_left, bisect_right
from datetime import UTC, datetime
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
            "latitude",
            "longitude",
            "designation",
            "capacity",
            "gross_area_m2",
            "accessible_toilet_count",
            "water_ml",
            "food_meal_units",
        ],
        str,
    ]
    shelter_values: tuple[str, ...] = ()
    encoding: Literal["utf-8-sig", "cp932"] = "utf-8-sig"


class HazardLayer(SnapshotInput):
    kind: Hazard
    category_field: str
    categories: dict[str, str] = Field(default_factory=dict)


class ElevationRecipe(RegionModel):
    source: Source
    observations_file: Path | None = None


class RegionRecipe(RegionModel):
    name: str = Field(min_length=1, max_length=160)
    population: tuple[EStatTable, ...] = Field(default=(), max_length=2)
    municipal: MunicipalList | None = None
    hazards: tuple[HazardLayer, ...] = Field(default=(), max_length=32)
    elevation: ElevationRecipe | None = None


class Recipe(RegionModel):
    regions: dict[Code, RegionRecipe] = Field(min_length=1, max_length=2000)


class FacilityValues(RegionModel):
    capacity: int | None = Field(default=None, ge=1, le=100_000)
    gross_area_m2: float | None = Field(default=None, gt=0, le=100_000, allow_inf_nan=False)
    accessible_toilet_count: int | None = Field(default=None, ge=0, le=20)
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
        source.model_dump(mode="json")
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
            if place is not None:
                old = coordinate(facility["latitude"], facility["longitude"])
                if old is not None and math.dist(old, place) > 0.0001:
                    raise ValueError(f"municipal and GSI coordinates conflict for {facility_id}")
                facility["longitude"], facility["latitude"] = place
                facility["coordinate_source_id"] = config.source.id
        else:
            if not mapped["name"] or mapped.get("designation") not in config.shelter_values:
                continue
            facility_id = f"MUNI-{native_id}"
            facility = {
                "id": facility_id,
                "name": mapped["name"],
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
        facility["values"] = values.model_dump(exclude_none=True)
        facility["values_source_id"] = config.source.id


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


def hazard_data(config: HazardLayer, root: Path, candidates: dict, sources: dict) -> list[dict]:
    raw = config.read(root)
    document = json.loads(raw)
    if document.get("type") != "FeatureCollection" or "crs" in document:
        raise ValueError("hazard snapshot must be a WGS84 GeoJSON FeatureCollection without CRS")
    features = document["features"]
    if not features:
        raise ValueError("hazard GeoJSON contains no features")
    add_source(sources, config.source, hashlib.sha256(raw).hexdigest())
    points = sorted(
        (place, key)
        for key, item in candidates.items()
        if (place := coordinate(item["latitude"], item["longitude"])) is not None
    )
    longitudes = [point[0][0] for point in points]
    hits: dict[str, set[str]] = {}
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
        for (left, bottom, right, top), (outer, *holes) in polygons(feature["geometry"]):
            for point, key in points[
                bisect_left(longitudes, left) : bisect_right(longitudes, right)
            ]:
                if (
                    bottom <= point[1] <= top
                    and _ring_contains(point, outer)
                    and not any(_ring_contains(point, hole) == 1 for hole in holes)
                ):
                    hits.setdefault(key, set()).add(legend)
    return [
        {
            "facility_id": key,
            "source_id": config.source.id,
            "kind": config.kind,
            "categories": sorted(hits.get(key, ())),
            "status": "intersects" if key in hits else "no_intersection",
        }
        for _, key in points
    ]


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
            "resolution": str(observation.get("hsrc") or "unknown")[:40],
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
    output = {}
    retrieved_at = datetime.now(UTC).isoformat()
    for code, region in sorted(recipe.regions.items()):
        population, sources = population_for_region(region, code, recipe_path.parent)
        base = shelters["rows"].get(code, {})
        rows = [dict(zip(base["columns"], row, strict=True)) for row in base.get("rows", [])]
        candidates = {
            f"GSI-{row['共通ID']}": {
                "id": f"GSI-{row['共通ID']}",
                "latitude": row.get("緯度"),
                "longitude": row.get("経度"),
            }
            for row in reversed(rows)
        }
        if region.municipal:
            municipal_facilities(region.municipal, recipe_path.parent, candidates, sources)
        selected = {
            key: item
            for key, item in candidates.items()
            if item.get("source_id") or item.get("values_source_id")
        }
        hazards: dict[str, list] = {}
        for layer in region.hazards:
            hazards.setdefault(layer.kind, []).extend(
                hazard_data(layer, recipe_path.parent, candidates, sources)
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
