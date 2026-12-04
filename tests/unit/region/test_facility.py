"""The generator gives each Scenario standard toilets, stations and station staff, and
standard plans give every room an accessible doorway and keep their requested shares.

These check the generator itself, so they build drafts directly. Stock and
resupply are checked in tests/unit/region/test_conditions.py, and the runs in
tests/integration/test_standard_provisioning.py.
"""

from __future__ import annotations

import pytest

from sheltersim.experiments.initial_scenario import (
    InitialScenarioBuilder,
    InitialScenarioRequest,
)
from sheltersim.region.facility import (
    SYNTHETIC_STAFFING_SOURCE_ID,
    FacilityDesignRequest,
    StandardShelterGenerator,
    shelter_staff,
    shelter_staff_assumption,
    standard_service_counts,
)
from sheltersim.region.models import ACCESSIBLE_ROUTE_MIN_WIDTH_M


def _draft(evacuees: int, duration_days: float = 1, **overrides: object):
    return InitialScenarioBuilder().build(
        InitialScenarioRequest(
            municipality="Synthetic municipality",
            disaster="earthquake",
            evacuees=evacuees,
            duration_days=duration_days,
            seed=7,
            **overrides,
        )
    )


def _kinds(scenario) -> dict[str, list]:
    grouped: dict[str, list] = {}
    for facility in scenario.facilities:
        grouped.setdefault(facility.kind, []).append(facility)
    return grouped


def test_standard_counts_take_the_larger_of_the_standard_and_the_demand() -> None:
    assert standard_service_counts(10) == {
        "toilet_standard": 1,
        "toilet_demand": 1,
        "water_station": 1,
        "meal_distribution": 1,
    }
    # 100 people: 1 per 50 gives 2 toilets, but 500 uses x 6 minutes needs 4 at 0.8 load.
    assert standard_service_counts(100) == {
        "toilet_standard": 2,
        "toilet_demand": 4,
        "water_station": 4,
        "meal_distribution": 1,
    }


def test_generated_facilities_follow_the_standard_counts() -> None:
    scenario = _draft(100).scenario
    kinds = _kinds(scenario)
    assert len(kinds["toilet"]) == 4
    assert {item.id for item in kinds["water_station"]} == {
        "water_station_main",
        "water_station_02",
        "water_station_03",
        "water_station_04",
    }
    assert {item.id for item in kinds["meal_distribution"]} == {"meal_distribution_main"}
    assert {item.zone_id for item in kinds["water_station"] + kinds["meal_distribution"]} == {
        "food"
    }
    # Entered accessible toilets still count on top of the planning standard.
    assert len(_kinds(_draft(100, accessible_toilet_count=3).scenario)["toilet"]) == 5


def test_each_station_gets_a_station_staff_member_in_its_zone() -> None:
    scenario = _draft(100).scenario
    general = [member for member in scenario.staff if member.zone_id == "staff"]
    station = [member for member in scenario.staff if member.zone_id == "food"]
    assert len(general) == 1
    assert "support" in general[0].skills
    assert len(station) == 5
    assert all(set(member.skills) == {"water_service", "meal_service"} for member in station)


@pytest.mark.parametrize(
    ("entered", "general", "station"), [(3, 1, 2), (1, 1, 0), (0, 0, 0), (20, 15, 5)]
)
def test_an_entered_staff_total_keeps_one_general_staff_member(
    entered: int, general: int, station: int
) -> None:
    draft = _draft(100, staff_count=entered)
    staff = draft.scenario.staff
    assert sum(member.zone_id == "staff" for member in staff) == general
    assert sum(member.zone_id == "food" for member in staff) == station
    record = next(
        item
        for item in draft.scenario.provenance["assumptions"]
        if item["source_id"] == SYNTHETIC_STAFFING_SOURCE_ID
    )
    assert record["value"]["entered_total"] == entered


@pytest.mark.parametrize(
    ("entered", "stations"), [(None, ["water_room", "food", "food"]), (3, ["water_room", "food"])]
)
def test_station_staff_are_placed_in_the_zones_of_their_stations(
    entered: int | None, stations: list[str]
) -> None:
    # An imported plan can put its water and meal stations in different zones.
    staff = shelter_staff(
        population=100,
        staff_count=entered,
        station_zone_ids=("water_room", "food", "food"),
        general_zone_id="sleeping",
    )

    assert [member.zone_id for member in staff] == ["sleeping", *stations]
    assert [member.id for member in staff] == [f"staff_{n:03d}" for n in range(1, len(staff) + 1)]
    record = shelter_staff_assumption(staff, entered_total=entered)
    assert record["value"] == {
        "total": len(staff),
        "general_staff": 1,
        "station_staff": len(stations),
        "station_staff_zone_ids": sorted(set(stations)),
        "entered_total": entered,
    }


@pytest.mark.parametrize("population", [10, 30, 100])
def test_small_standard_plans_give_every_room_an_accessible_doorway(population: int) -> None:
    design = StandardShelterGenerator().generate(FacilityDesignRequest(population=population))
    assert all(
        route.accessible and route.width_m >= ACCESSIBLE_ROUTE_MIN_WIDTH_M
        for route in design.geometry.routes
    )
    assert design.capacity_supported >= population
    layout = next(row for row in design.assumptions if row["subject"] == "standard_shelter_layout")
    assert layout["value"]["frontage_widened_zones"]
    assert any("出入口幅" in warning for warning in design.warnings)


def test_large_standard_plans_keep_their_requested_shares() -> None:
    design = StandardShelterGenerator().generate(FacilityDesignRequest(population=300))
    layout = next(row for row in design.assumptions if row["subject"] == "standard_shelter_layout")
    assert layout["value"]["frontage_widened_zones"] == []
    assert layout["value"]["zone_shares"]["intake"] == pytest.approx(0.05)


def _rect_zone(zone_id: str, x0: float, x1: float, y0: float, y1: float):
    from sheltersim.contracts.extensions import PhysicalZone, Point2D

    return PhysicalZone(
        zone_id=zone_id,
        polygon=(
            Point2D(x=x0, y=y0),
            Point2D(x=x1, y=y0),
            Point2D(x=x1, y=y1),
            Point2D(x=x0, y=y1),
        ),
        usable_area_m2=1,
    )


@pytest.mark.parametrize(
    "inner",
    [(0, 5, 0, 10), (3, 7, 0, 10)],
    ids=["shares-three-sides", "spans-full-height"],
)
def test_zone_overlap_check_rejects_containment_with_vertices_on_the_boundary(
    inner: tuple[float, float, float, float],
) -> None:
    """A zone lying inside another, with every vertex on the outer boundary, overlaps."""
    from sheltersim.region.facility import _validate_physical_zone_polygons

    with pytest.raises(ValueError, match="overlap in area"):
        _validate_physical_zone_polygons(
            (_rect_zone("outer", 0, 10, 0, 10), _rect_zone("inner", *inner))
        )


def test_zone_overlap_check_accepts_zones_that_only_share_an_edge() -> None:
    from sheltersim.region.facility import _validate_physical_zone_polygons

    _validate_physical_zone_polygons(
        (
            _rect_zone("left", 0, 5, 0, 10),
            _rect_zone("right", 5, 10, 0, 10),
            _rect_zone("upper_right", 10, 12, 0, 4),
        )
    )


def test_revalidation_rejects_a_sleeping_zone_that_covers_the_quiet_zone() -> None:
    """Widening sleeping over all of quiet, which would count the quiet floor twice, is invalid.

    The result still reports the capacity of the edited plan, as for any other error; the
    invalid status is what keeps it from approval.
    """
    from sheltersim.contracts.extensions import Point2D
    from sheltersim.region.facility import revalidate_standard_facility

    design = StandardShelterGenerator().generate(
        FacilityDesignRequest(population=200, gross_area_m2=1500)
    )
    zones = {zone.zone_id: zone for zone in design.geometry.zones}
    sleeping, quiet = zones["sleeping"], zones["quiet"]
    quiet_right = max(point.x for point in quiet.polygon)
    widened = sleeping.model_copy(
        update={
            "polygon": tuple(
                Point2D(x=quiet_right if point.x > 0 else point.x, y=point.y)
                for point in sleeping.polygon
            ),
            "usable_area_m2": sleeping.usable_area_m2 + quiet.usable_area_m2,
        }
    )
    geometry = design.geometry.model_copy(
        update={
            "zones": tuple(
                widened if zone.zone_id == "sleeping" else zone for zone in design.geometry.zones
            )
        }
    )

    result = revalidate_standard_facility(design, geometry=geometry)

    assert result.status == "invalid"
    assert "zone_overlap_or_topology" in {issue.code for issue in result.issues}


@pytest.mark.parametrize(
    ("facility_id", "footprint_m2"),
    [
        ("intake_desk", 1.0),
        ("intake_desk", 2.0),
        ("medical_desk", 2.0),
        ("quiet_support", 4.0),
        ("quiet_support", 6.0),
    ],
)
def test_generated_equipment_footprint_passes_unedited_revalidation(
    facility_id: str, footprint_m2: float
) -> None:
    """A plan straight from the generator, with no edits, passes its own recheck.

    A footprint pushed back into its zone must stay off the partition wall on the zone
    edge, which the recheck reports as equipment_overlaps_wall.
    """
    from sheltersim.region.facility import revalidate_standard_facility

    design = StandardShelterGenerator().generate(
        FacilityDesignRequest(
            population=100,
            equipment=({"facility_id": facility_id, "capacity": 1, "footprint_m2": footprint_m2},),
        )
    )
    result = revalidate_standard_facility(design)
    assert result.status != "invalid", [(item.code, item.message) for item in result.issues]


def _quiet_obstacle_revalidation(gap_m: float):
    """Revalidate a standard plan with a 1 m x 1 m obstacle inside the quiet zone,
    ``gap_m`` metres east of the sleeping/quiet partition."""
    from sheltersim.contracts.spatial import Point2D
    from sheltersim.region.facility import FacilityObstacle, revalidate_standard_facility

    design = StandardShelterGenerator().generate(
        FacilityDesignRequest(population=200, gross_area_m2=1500)
    )
    zones = {zone.zone_id: zone for zone in design.geometry.zones}
    partition_x = max(point.x for point in zones["sleeping"].polygon)
    assert partition_x == min(point.x for point in zones["quiet"].polygon)
    x0 = partition_x + gap_m
    y0 = 28.0
    obstacle = FacilityObstacle(
        obstacle_id="quiet_cabinet",
        polygon=(
            Point2D(x=x0, y=y0),
            Point2D(x=x0 + 1.0, y=y0),
            Point2D(x=x0 + 1.0, y=y0 + 1.0),
            Point2D(x=x0, y=y0 + 1.0),
        ),
    )
    editable = design.editable_geometry.model_copy(update={"obstacles": (obstacle,)})
    return revalidate_standard_facility(design, editable_geometry=editable)


@pytest.mark.parametrize("gap_m", [-0.5, 0.0, 0.05, -1.0, -1.05])
def test_only_an_obstacle_straddling_the_sleeping_partition_crosses_a_zone_boundary(
    gap_m: float,
) -> None:
    """An obstacle in quiet that only touches the sleeping partition crosses nothing.

    The 1 m obstacle straddles the partition at -0.5, lies in quiet at 0.0 and 0.05, and
    lies in sleeping at -1.0 and -1.05.
    """
    result = _quiet_obstacle_revalidation(gap_m)
    codes = [issue.code for issue in result.issues]
    if gap_m == -0.5:
        assert codes == ["obstacle_crosses_zone_boundary"]
    else:
        assert result.status == "valid", codes


@pytest.mark.parametrize("inset_m", [0.005, 0.02])
def test_an_entered_equipment_position_must_leave_room_for_the_footprint_off_the_wall(
    inset_m: float,
) -> None:
    """A footprint stays 1 cm off the zone edge, so it must still contain its facility."""
    from sheltersim.region.facility import (
        EQUIPMENT_FOOTPRINT_WALL_GAP_M,
        revalidate_standard_facility,
    )

    plain = StandardShelterGenerator().generate(FacilityDesignRequest(population=100))
    intake = next(zone for zone in plain.geometry.zones if zone.zone_id == "intake")
    min_x = min(point.x for point in intake.polygon)
    desk_y = plain.geometry.facility_points["intake_desk"].y
    request = FacilityDesignRequest(
        population=100,
        equipment=(
            {
                "facility_id": "intake_desk",
                "capacity": 1,
                "footprint_m2": 1.0,
                "position_m": {"x": min_x + inset_m, "y": desk_y},
            },
        ),
    )
    if inset_m < EQUIPMENT_FOOTPRINT_WALL_GAP_M:
        with pytest.raises(ValueError, match="too close to its zone edge"):
            StandardShelterGenerator().generate(request)
        return
    design = StandardShelterGenerator().generate(request)
    footprint = design.editable_geometry.equipment_footprints[0]
    assert min(point.x for point in footprint.polygon) == pytest.approx(
        min_x + EQUIPMENT_FOOTPRINT_WALL_GAP_M
    )
    assert revalidate_standard_facility(design).status == "valid"
