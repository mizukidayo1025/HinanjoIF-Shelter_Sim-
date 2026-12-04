"""Public data providers: the JSON cache and the GSI shelter CSV download.

How the regional research combines providers and LLM search is checked in
tests/unit/region/test_research.py.
"""

from __future__ import annotations

import pytest

from sheltersim.region import providers


def test_public_json_cache_strips_app_id_and_accepts_query_pairs(
    monkeypatch,
) -> None:
    class Response:
        status = 200

        def __enter__(self):
            return self

        def __exit__(self, *_args):
            return None

        def read(self, _limit):
            return b"[]"

    class Opener:
        def __init__(self) -> None:
            self.urls: list[str] = []

        def open(self, request, *, timeout):
            assert timeout == providers._TIMEOUT_SECONDS
            self.urls.append(request.full_url)
            return Response()

    opener = Opener()
    monkeypatch.setattr(providers, "build_opener", lambda *_args: opener)
    providers.clear_region_provider_cache()
    url = (
        "https://api.e-stat.go.jp/rest/3.0/app/json/getStatsList"
        "?appId=secret-a&searchWord=%E4%BB%99%E5%8F%B0%E5%B8%82"
    )

    assert providers._get_json(url) == []
    assert providers._get_json(url.replace("secret-a", "secret-b")) == []
    assert len(opener.urls) == 1
    assert "appId=secret-a" in opener.urls[0]
    providers.clear_region_provider_cache()


_SUMIDA_SHELTER_CSV = (
    "共通ID,都道府県名及び市町村名,施設・場所名,住所,受入対象者,緯度,経度\n"
    "E1310700001111,東京都墨田区,押上小学校,東京都墨田区押上3-46-17,,35.712,139.819\n"
).encode("utf-8")


class _HttpLikeResponse:
    """Mimic http.client: the body is read in pieces and fp closes once it is all read."""

    status = 200

    def __init__(self, body: bytes, *, socket_timeout_supported: bool = True) -> None:
        self._body = body
        self.headers = {"Content-Length": str(len(body))}
        self.timeouts: list[float] = []
        sock = type("Sock", (), {"settimeout": lambda _self, value: self.timeouts.append(value)})()
        raw = type("Raw", (), {})()
        if socket_timeout_supported:
            raw._sock = sock
        self.fp = type("Fp", (), {"raw": raw})()

    def __enter__(self):
        return self

    def __exit__(self, *_args):
        return None

    def isclosed(self) -> bool:
        return self.fp is None

    def read1(self, size: int) -> bytes:
        chunk, self._body = self._body[:size], self._body[size:]
        if not self._body:
            self.fp = None
        return chunk


def _serve_csv(monkeypatch, response: _HttpLikeResponse) -> None:
    class Opener:
        def open(self, _request, *, timeout):
            assert timeout == providers._TIMEOUT_SECONDS
            return response

    monkeypatch.setattr(providers, "build_opener", lambda *_args: Opener())
    providers.clear_region_provider_cache()


def test_gsi_shelter_csv_download_completes_when_the_response_closes(monkeypatch) -> None:
    # Reading the last bytes closes an http.client response; setting the read timeout
    # on it afterwards failed, so every complete download used to be discarded.
    response = _HttpLikeResponse(_SUMIDA_SHELTER_CSV)
    _serve_csv(monkeypatch, response)

    lookup = providers.GsiShelterProvider().search_municipality("東京都墨田区", "13107")

    assert lookup.status == "matched"
    assert lookup.complete
    assert [row["施設・場所名"] for row in lookup.shelters] == ["押上小学校"]
    assert response.timeouts  # every read while open was bounded
    providers.clear_region_provider_cache()


def test_gsi_shelter_csv_still_rejects_an_open_response_without_a_read_timeout(
    monkeypatch,
) -> None:
    _serve_csv(monkeypatch, _HttpLikeResponse(_SUMIDA_SHELTER_CSV, socket_timeout_supported=False))

    with pytest.raises(providers.RegionProviderError, match="could not be bounded"):
        providers.GsiShelterProvider().search_municipality("東京都墨田区", "13107")
    providers.clear_region_provider_cache()


def test_gsi_shelter_rows_hold_each_code_s_matchable_rows_for_the_browser(monkeypatch) -> None:
    """The site's rows by municipality code (#332): for each code of the index, the rows of an
    overnight-shelter common ID with a facility name, in the CSV's order, repeats kept, with
    whether the municipality name is blank and the columns the research reads (None for a
    column the CSV lacks); each pass of `search_municipality` is made from them."""
    import hashlib

    from support.core_research import NOW, ROWS_CSV, SHELTER_CSV

    def snapshot(text: str) -> providers.GsiCsvSnapshot:
        raw = text.encode("utf-8")
        return providers.GsiCsvSnapshot(
            sha256=hashlib.sha256(raw).hexdigest(), retrieved_at=NOW, text=text
        )

    rows = providers.gsi_shelter_rows(snapshot(ROWS_CSV))
    assert list(rows) == list(providers.gsi_shelter_index(snapshot(ROWS_CSV))["codes"])
    first = rows["13901"]
    assert first["format"] == providers.GSI_SHELTER_ROWS_FORMAT
    assert first["sha256"] == hashlib.sha256(ROWS_CSV.encode("utf-8")).hexdigest()
    assert first["columns"] == ["named", *providers.GSI_SHELTER_ROW_COLUMNS]
    ids = [row[1] for row in first["rows"]]
    # No blank facility name (…0009…) and no emergency site (…0010…); the repeat of …0001… kept.
    assert ids == [
        "E1390100001111",
        "E1390100002121",
        "E1390100003111",
        "E1390100004111",
        "E1390100005111",
        "E1390100006111",
        "E1390100001111",
        "E1390100007111",
        "E1390100008111",
    ]
    assert [row[0] for row in first["rows"]] == [True] * 7 + [False] * 2
    padded = [" 合成甲福祉館 ", "", "35.6", "139.6", "高齢者等", "  車いす可  "]
    assert first["rows"][1][2:] == padded
    assert len(rows["13903"]["rows"]) == 501

    def lookup(name: str, code: str | None) -> list[str]:
        found = providers.GsiShelterProvider().search_municipality(name, municipality_code=code)
        return [row["共通ID"] for row in found.shelters]

    def first_of_each(selected: list[list[object]]) -> list[object]:
        seen: set[object] = set()
        return [row[1] for row in selected if not (row[1] in seen or seen.add(row[1]))]

    monkeypatch.setattr(providers, "_get_gsi_shelter_snapshot", lambda _url: snapshot(ROWS_CSV))
    assert lookup("合成県甲市", None) == first_of_each(first["rows"])
    assert lookup("甲", "13901") == first_of_each([row for row in first["rows"] if row[0]])
    # A CSV without the municipality's notes column.
    corpus = providers.gsi_shelter_rows(snapshot(SHELTER_CSV))
    assert {row[-1] for code in corpus for row in corpus[code]["rows"]} == {None}


def test_estat_fetch_table_reads_values_from_the_dollar_key(monkeypatch) -> None:
    """e-Stat API 3.0 JSON puts each VALUE's number in "$", not "@value".

    The VALUE below is the getStatsData example in the official e-Stat API 3.0 manual
    (https://www.e-stat.go.jp/api/api-info/e-stat-manual3-0).
    """
    document = {
        "GET_STATS_DATA": {
            "STATISTICAL_DATA": {
                "TABLE_INF": {"@id": "0003084821", "TITLE": {"$": "世帯の家族類型"}},
                "CLASS_INF": {
                    "CLASS_OBJ": [
                        {"@id": "area", "CLASS": [{"@code": "00000", "@name": "全国"}]},
                        {"@id": "cat01", "CLASS": [{"@code": "000", "@name": "総数"}]},
                    ]
                },
                "DATA_INF": {
                    "VALUE": [
                        {
                            "@tab": "006",
                            "@cat01": "000",
                            "@area": "00000",
                            "@time": "2012000000",
                            "@unit": "世帯",
                            "@annotation": "J1",
                            "$": "28547900",
                        }
                    ]
                },
            }
        }
    }
    monkeypatch.setattr(providers, "_get_json_object", lambda _url: document)

    observations = providers.EStatProvider(app_id="placeholder").fetch_table("0003084821", "00000")

    assert [item["value"] for item in observations] == [28547900.0]


# e-Stat lists the table item (表章項目) as the class object "tab", beside cat01... and
# answers getStatsData values with "@tab". The API selects it with cdTab.
_ESTAT_TAB_CLASS_OBJECTS = [
    {
        "@id": "tab",
        "@name": "表章項目",
        "CLASS": [
            {"@code": "020", "@name": "人口", "@unit": "人"},
            {"@code": "1180", "@name": "人口構成比", "@unit": "%"},
        ],
    },
    {
        "@id": "cat01",
        "@name": "年齢",
        "CLASS": [
            {"@code": "001", "@name": "0～14歳"},
            {"@code": "002", "@name": "15～64歳"},
            {"@code": "003", "@name": "65歳以上"},
        ],
    },
    {"@id": "area", "@name": "地域", "CLASS": {"@code": "13107", "@name": "墨田区"}},
    {"@id": "time", "@name": "時間軸", "CLASS": {"@code": "2020000000", "@name": "2020年"}},
]


def _estat_tab_document(url: str) -> dict:
    if "getMetaInfo" in url:
        return {
            "GET_META_INFO": {
                "METADATA_INF": {
                    "TABLE_INF": {"@id": "0003445139", "TITLE": "年齢別人口"},
                    "CLASS_INF": {"CLASS_OBJ": _ESTAT_TAB_CLASS_OBJECTS},
                }
            }
        }
    values = []
    for tab, unit, numbers in (
        ("020", "人", (30000, 180000, 62000)),
        ("1180", "%", (11.0, 66.2, 22.8)),
    ):
        for cat, number in zip(("001", "002", "003"), numbers, strict=True):
            values.append(
                {
                    "@tab": tab,
                    "@cat01": cat,
                    "@area": "13107",
                    "@time": "2020000000",
                    "@unit": unit,
                    "$": str(number),
                }
            )
    return {
        "GET_STATS_DATA": {
            "STATISTICAL_DATA": {
                "TABLE_INF": {"TITLE": "年齢別人口"},
                "CLASS_INF": {"CLASS_OBJ": _ESTAT_TAB_CLASS_OBJECTS},
                "DATA_INF": {"VALUE": values},
            }
        }
    }


def test_estat_table_item_offered_by_describe_table_can_be_selected(monkeypatch) -> None:
    """A dimension describe_table offers (tab) is accepted by fetch_table and sent as cdTab."""
    urls: list[str] = []

    def fake_get(url: str) -> dict:
        urls.append(url)
        return _estat_tab_document(url)

    monkeypatch.setattr(providers, "_get_json_object", fake_get)
    provider = providers.EStatProvider(app_id="test-app")
    metadata = provider.describe_table("0003445139")
    offered = {item["dimension_id"]: item for item in metadata["dimensions"]}
    assert offered["tab"]["choices"][0]["code"] == "020"

    provider.fetch_table(
        "0003445139", "13107", period_code="2020000000", category_codes={"tab": "020"}
    )
    assert "cdTab=020" in urls[-1]


def test_estat_rows_that_differ_only_by_table_item_keep_the_table_item(monkeypatch) -> None:
    """Without a tab selection, count and share rows must not share one category_codes."""
    monkeypatch.setattr(providers, "_get_json_object", _estat_tab_document)
    records = providers.EStatProvider(app_id="test-app").fetch_table(
        "0003445139", "13107", period_code="2020000000"
    )

    keys = [tuple(sorted(r["category_codes"].items())) for r in records]
    assert len(records) == 6 and len(set(keys)) == len(keys)
    assert records[0]["category_codes"] == {"tab": "020", "cat01": "001"}
    assert records[0]["category_labels"] == {"tab": "人口", "cat01": "0～14歳"}
