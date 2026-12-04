"""Deployment-configured regional JSON sources: which rows a research request keeps."""

from __future__ import annotations

from datetime import UTC, datetime

from sheltersim.region import additional_providers
from sheltersim.region.additional_providers import (
    ConfiguredRegionalDataProvider,
    ConfiguredRegionalSource,
    JsonSnapshot,
)
from sheltersim.region.models import RegionResearchRequest


def _code_only_source(geographic_scope: str = "全国") -> ConfiguredRegionalSource:
    return ConfiguredRegionalSource(
        data_kind="municipal_plan",
        source_id="SRC-TEST-PLAN",
        title="テスト自治体計画",
        publisher="テスト",
        url="https://example.org/plans.json",
        allowed_hosts=("example.org",),
        geographic_scope=geographic_scope,
        source_kind="municipal",
        license_note="test",
        fields={
            "metric": "metric",
            "value": "value",
            "unit": "unit",
            "geographic_scope": "scope",
            "period": "period",
            "applicability": "applicability",
        },
        municipality_code_field="code",
    )


def _stub_download(monkeypatch) -> None:
    document = {
        "records": [
            {
                "code": "22130",
                "metric": "備蓄水",
                "value": 100,
                "unit": "L",
                "scope": "浜松市",
                "period": "2026",
            },
            {
                "code": "01100",
                "metric": "備蓄水",
                "value": 9999,
                "unit": "L",
                "scope": "札幌市",
                "period": "2026",
            },
        ]
    }
    snapshot = JsonSnapshot(
        document=document,
        content_sha256="0" * 64,
        retrieved_at=datetime.now(UTC),
    )
    monkeypatch.setattr(additional_providers, "_download_json", lambda *_a, **_k: snapshot)


def test_code_only_rows_of_other_municipalities_are_excluded_without_selected_code(
    monkeypatch,
) -> None:
    _stub_download(monkeypatch)
    provider = ConfiguredRegionalDataProvider((_code_only_source(),))

    with_code = provider.acquire(
        RegionResearchRequest(
            municipality_query="静岡県浜松市", municipality_code="22130", disaster="地震"
        )
    )
    assert [item.value for item in with_code.municipal_plan_observations] == [100]

    without_code = provider.acquire(
        RegionResearchRequest(municipality_query="静岡県浜松市", disaster="地震")
    )
    assert [item.value for item in without_code.municipal_plan_observations] == []


def test_code_only_rows_follow_the_source_scope_without_selected_code(monkeypatch) -> None:
    """Like rows without a code or name, they are kept when the source covers the request."""
    _stub_download(monkeypatch)
    provider = ConfiguredRegionalDataProvider((_code_only_source("静岡県浜松市"),))

    result = provider.acquire(
        RegionResearchRequest(municipality_query="静岡県浜松市", disaster="地震")
    )

    assert [item.value for item in result.municipal_plan_observations] == [100, 9999]
    assert all(
        "municipality=configuration_scope_only" in item.applicability
        for item in result.municipal_plan_observations
    )
