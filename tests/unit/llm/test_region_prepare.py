"""`parse_scenario_text` without an API key, and the core's port of it (#294).

The browser parses the Scenario screen's text in the core (`sheltersim_core::scenario::text`).
For each text here (the corpus's, #293, and texts at the edges of the rules: Unicode digits and
spaces, `re.IGNORECASE`'s non-ASCII letters, word boundaries, numbers Python's `float` refuses,
fallbacks longer than the prompt's schema allows), the core must give what Python gives with the
offline router: the request's dump, `missing_fields`, `source`, `warnings` and `input_sha256`, or
the same refusal (Python's ValueError, which the server answers with 400).
"""

from __future__ import annotations

import json
from typing import Any

import pytest

TEXTS = [
    # The rules' fields one by one.
    "墨田区で地震が発生。避難者100人、7日間。高齢者や子ども連れの支援ニーズも見たい。",
    "横浜市で地震。避難者150人、5日間。8人の職員、車いすトイレ2基、延床面積1,200m2。",
    "墨田区で地震。避難者30人、1日。トイレ0基。",
    "墨田区で地震。避難者300人、2日間。20基のトイレ。",
    "墨田区で地震。避難者50人、3日間。飲料水300L、食料600食。",
    "墨田区で地震。避難者10人、1日。備蓄水: 5000ml、食料: 30食。",
    "墨田区で地震。避難者50人、3日間。水200リットル。",
    "墨田区で地震。避難者50人、3日間。食料150食。",
    "墨田区で猛暑。避難者35人、2日間、シード7。夏の午後。",
    "札幌市で大雪、避難者200名、2.5日。冬の夜。",
    "名古屋市で台風。120人、12時間。",
    "神戸市で地震、避難者80人、2週間の想定。",
    "墨田区（自治体コード: 13107）で地震。避難者40人、2日間。",
    "東京都墨田区で地震が発生。避難者45人、3日間。",
    "神奈川県横浜市で洪水。避難者60人、2日。",
    "北海道で大雪。避難者10人、1日。",
    "Earthquake in Sumida with 40 people for 2 days.",
    "Flood in New York, 12 evacuees, 3 days",
    "flood IN Springfield. 5 people 1 day",
    "Typhoon in Ōsaka; 7 people 2d",
    "in Tokyo 3 people 2 days earthquake",
    "墨田区で地震。避難者20人、1日。0人の職員で運営。",
    "仙台市で津波。避難者30人、1日。ペット同伴の人がいる。",
    "墨田区で洪水。避難者90人、4日間。ペット、授乳、個室、車いす対応を確認したい。",
    "合成村で地震。避難者15人、1日。",
    "避難所の様子を見たい。",
    "墨田区で地震が発生。",
    "墨田区で地震。避難者10,000人、7日間。",
    # Python's Unicode classes and IGNORECASE.
    "墨田区で地震。自治体コード：１３１０７。避難者40人、2日間。",
    "墨田区で地震。自治体コード 131070。避難者40人、2日間。",
    "墨田区で地震。市町村コード=13107５。避難者40人、2日間。",
    "墨田区で地震。避難者40　人、2\x1c日間。",
    "墨田区で地震。避難者40\x1d\x1e人、2 日間、シード 9。",
    "墨田区で地震。40 PEOPLE, 2 DAYS, SEED: 11",
    "墨田区で地震。40 ſeed 3 people, 2 dayſ",
    "墨田区で地震。40 people, water stocK 30 L, food 20 meal units, 2 days",
    "Earthquake ın Kobe. 40 people 2 days",
    "Earthquake İN Kobe. 40 people 2 days",
    "東京in Tokyo flood 3 people 1 day",
    "flood _in Osaka 3 people 1 day",
    "flood in  Ab 3 people 1 day",
    "flood in A, 3 people 1 day",
    "flood in Aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa 3 people 1 day",
    "flood in New Orleans during 3 people 1 day",
    "flood in Kyoto\n",
    "flood in Kyoto\n\n",
    # Numbers: hours and weeks, decimals, sizes, what float() refuses.
    "墨田区で地震。避難者40人、1時間。",
    "墨田区で地震。避難者40人、36 hours。",
    "墨田区で地震。避難者40人、3 weeks。",
    "墨田区で地震。避難者40人、1.5.5日。",
    "墨田区で地震。避難者40人、2日、延床面積1.2.3㎡。",
    "墨田区で地震。避難者40人、2日、面積1,234.5 平方メートル。",
    "墨田区で地震。避難者40人、2日、面積12345678901234567m2。",
    "墨田区で地震。避難者40人、2日、水 1.5 L、食料 1,000 食分。",
    "墨田区で地震。避難者40人、2日、水の在庫 2.5ℓ。",
    "墨田区で地震。避難者40人、2日、在庫水=1000mL。",
    "墨田区で地震。避難者40人、2日、水0.0005L。",
    "墨田区で地震。避難者40人、2日、水0.0015L。",
    "墨田区で地震。避難者0人、2日。",
    "墨田区で地震。避難者0040人、2日。",
    "墨田区で地震。避難者1234567890123人、2日。",
    "墨田区で地震。避難者40人、0日。",
    "墨田区で地震。避難者40人、2日。トイレ 12345 基。",
    "墨田区で地震。避難者40人、2日。123456789012345.5日",
    "墨田区で地震。避難者40人、2日間、seed 99999999999999999999。",
    "墨田区で地震。避難者40人、春、秋。Spring.",
    "STORM_SURGE in Chiba 3 people 1 day",
    "高潮と津波。千葉市。避難者5人。",
    "Wheelchair users, PRIVACY, an Infant and a Pet. 墨田区で地震。避難者5人。",
    "県県県県県県県市で地震。避難者5人。",
    "あいうえおかきくけこさしすせそたちつてとなにぬねのはひふへほまみむめも市で地震。避難者5人。",
    "大阪府大阪市北区で地震。避難者5人。",
    "京都府で地震。避難者5人。",
    # Municipalities, durations, counts and seasons other words must not give (#694-#696).
    "避難所は静岡県浜松市、地震、300人、3日間",
    "令和6年1月1日の地震で石川県輪島市の体育館に300人が7日間避難",
    "熊本県益城町の小学校区で地震、100人",
    "新潟県十日町市で大雪。避難者5人。兵庫県たつの市",
    "仙台市で3月11日の地震、300人、7日間",
    "Flood in Sendai for 300 evacuees, seed 42 duration 3 days",
    "Flood in Sendai, 250 evacuees, 12 dogs allowed, 5 days",
    "Flood in Sendai, 2 wheelchair users, 40 people",
    "Flood in Sendai, 40 people, 3 hours. 2 households",
    "静岡県浜松市で地震。職員5人、避難者300人、3日間",
    "静岡県浜松市で地震。スタッフ：12名、5人の職員、避難者1,300人",
    "静岡県浜松市で地震。職員15人、避難者なし",
    "静岡県浜松市で地震。トイレ10基、避難者300人、3日間",
    "静岡県浜松市で地震。多目的トイレ 3 台、避難者300人",
    "秋田県秋田市で地震、300人、3日間",
    "埼玉県春日部市で洪水、200人が避難",
    "墨田区で豪雨による rainfall 被害、洪水、避難者50人、2日間",
    "札幌市で大雪、避難者200名。冬季の夜。真冬",
    "Flood in Sendai, 30 people, FALL_ season, autumn.",
    # Refusals.
    "",
    "   　\x1c",
    "あ" * 4001,
    "墨田区で地震。避難者40人、2日。" + "あ" * 3980,
]


def _python(text: str) -> tuple[str, Any]:
    """What the server's parse gives offline: ("ok", the fields) or ("error", the class)."""
    from sheltersim.llm.provider import LLMRouter
    from sheltersim.llm.region_prepare import parse_scenario_text

    try:
        parsed = parse_scenario_text(text, router=LLMRouter())
    except (ValueError, OverflowError) as error:
        return "error", "ValueError" if isinstance(error, ValueError) else type(error).__name__
    request = None if parsed.request is None else parsed.request.model_dump(mode="json")
    if request is not None:
        request["field_origins"] = dict(sorted(request["field_origins"].items()))
    return "ok", {
        "request": request,
        "missing_fields": list(parsed.missing_fields),
        "source": parsed.source,
        "warnings": list(parsed.warnings),
        "input_sha256": parsed.input_sha256,
    }


def _core(text: str) -> tuple[str, Any]:
    import sheltersim_native

    from sheltersim.native import Unsupported

    try:
        parsed = json.loads(sheltersim_native.scenario_text_parse(text))
    except Unsupported:
        return "unsupported", None
    except ValueError:
        return "error", "ValueError"
    if parsed["request"] is not None:
        origins = parsed["request"]["field_origins"]
        parsed["request"]["field_origins"] = dict(sorted(origins.items()))
    return "ok", parsed


def _corpus_texts() -> list[str]:
    """The texts the corpus's cases post (#293)."""
    from support.scenario_corpus import CORPUS_PATH, expand

    cases = expand(json.loads(CORPUS_PATH.read_text(encoding="utf-8")))
    texts: list[str] = []
    for case in cases.values():
        text = case.get("body", {}).get("text")
        if isinstance(text, str) and text not in texts:
            texts.append(text)
    return texts


@pytest.mark.parametrize("text", TEXTS, ids=range(len(TEXTS)))
def test_the_core_parses_a_scenario_text_as_python_does_offline(text: str) -> None:
    python = _python(text)
    core = _core(text)

    if core[0] == "unsupported":
        # The request contract does not compute it (#295); Python accepts it.
        assert python[0] == "ok"
        return
    assert core == python


def test_the_core_parses_the_corpus_texts_as_python_does() -> None:
    texts = _corpus_texts()
    assert len(texts) >= 30
    for text in texts:
        assert _core(text) == _python(text), text


def test_the_regex_classes_table_is_what_its_tool_writes() -> None:
    """`native/core/src/text/classes.rs` holds `re`'s `\\d`, `\\s` and `\\w` of this Python."""
    import importlib.util

    from support.paths import CORE_TEST_DATA

    tool = CORE_TEST_DATA.parents[1] / "tools" / "regex_classes_table.py"
    spec = importlib.util.spec_from_file_location("regex_classes_table", tool)
    assert spec is not None and spec.loader is not None
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    assert module.TABLE.read_text(encoding="utf-8") == module.text()


def test_the_scenario_text_task_and_its_answers_are_what_the_tool_writes() -> None:
    """The task the relay sends and the core checks answers with (#421), and the LLM answers with
    what Python's parse makes of each (`native/core/tests/scenario_text.rs` compares the core),
    are Python's today; `native/core/tools/scenario_text_task.py` writes them again."""
    from pathlib import Path

    from support.core_scenario_text import answers_text, task_text

    root = Path(__file__).resolve().parents[3]
    task = root / "native" / "core" / "src" / "scenario" / "scenario_text_task.json"
    answers = root / "native" / "core" / "tests" / "data" / "scenario_text_answers.json"
    assert task.read_text(encoding="utf-8") == task_text(), (
        "run native/core/tools/scenario_text_task.py"
    )
    assert answers.read_text(encoding="utf-8") == answers_text(), (
        "run native/core/tools/scenario_text_task.py"
    )


def _scheduled_answer() -> str:
    """An LLM answer with a piece of equipment, a scheduled outage and a staff shift."""
    from support.core_scenario_text import _contract

    conditions = _contract()["operational_conditions"]
    conditions["equipment"] = [{"facility_id": "toilet_01", "capacity": 4, "working_units": 3}]
    conditions["scheduled"] = [
        {
            "kind": "facility_outage",
            "facility_id": "toilet_01",
            "start_minute": 60,
            "end_minute": 120,
            "units_out": 1,
        }
    ]
    conditions["staff_shifts"] = [{"staff_id": "s1", "start_minute": 0, "end_minute": 480}]
    return json.dumps(_contract(operational_conditions=conditions), ensure_ascii=False)


@pytest.mark.parametrize(
    "text",
    [
        "静岡県浜松市で地震、300人、3日間。toilet_01 は60分から120分まで1基停止。",
        "静岡県浜松市で地震、300人、3日間。飲料水900L、食料2700食。"
        "toilet_01 は60分から120分まで1基停止。",
    ],
    ids=["no-stock", "stock"],
)
def test_the_llm_s_equipment_schedule_and_shifts_survive_the_stock_the_rules_read(
    text: str,
) -> None:
    """The stock the rules read is merged with the LLM's operational conditions: its equipment,
    scheduled outage and staff shift stay (#692; the rules' empty lists were tuples)."""
    from support.core_scenario_text import python_answer

    answer = python_answer(text, _scheduled_answer())
    assert answer["kind"] == "ok"
    assert answer["value"]["source"] == "prepare_llm"
    conditions = answer["value"]["request"]["operational_conditions"]
    assert [item["facility_id"] for item in conditions["equipment"]] == ["toilet_01"]
    assert [item["kind"] for item in conditions["scheduled"]] == ["facility_outage"]
    assert [item["staff_id"] for item in conditions["staff_shifts"]] == ["s1"]


@pytest.mark.parametrize(
    ("text", "expected"),
    [
        ("避難所は静岡県浜松市、地震、300人、3日間", "静岡県浜松市"),
        ("令和6年1月1日の地震で石川県輪島市の体育館に300人が7日間避難", "石川県輪島市"),
        ("熊本県益城町の小学校区で地震、100人", "熊本県益城町"),
        ("大阪府大阪市北区で地震。避難者5人。", "大阪府大阪市北区"),
        ("新潟県十日町市で大雪。避難者5人。", "新潟県十日町市"),
        ("兵庫県たつの市で地震。避難者5人。", "兵庫県たつの市"),
    ],
)
def test_the_municipality_starts_at_the_prefecture_and_ends_at_the_municipality(
    text: str, expected: str
) -> None:
    """The prefecture is one of the 47, not the words before it, and the name ends at the
    municipality (and a ward right after it), not at a later 区 or 町 (#694)."""
    from sheltersim.llm.region_prepare import parse_scenario_text

    parsed = parse_scenario_text(text)
    assert parsed.request is not None
    assert parsed.request.municipality == expected


@pytest.mark.parametrize(
    ("text", "days"),
    [
        ("令和6年1月1日の地震で石川県輪島市の体育館に300人が7日間避難", 7.0),
        ("仙台市で3月11日の地震、300人、7日間", 7.0),
        ("Flood in Sendai for 300 evacuees, seed 42 duration 3 days", 3.0),
        ("Flood in Sendai, 250 evacuees, 12 dogs allowed, 5 days", 5.0),
    ],
)
def test_the_duration_is_the_stated_period_not_a_date_or_another_number(
    text: str, days: float
) -> None:
    """A day of a date (`1月1日`) and a number before a word starting with d are not the
    duration (#695)."""
    from sheltersim.llm.region_prepare import parse_scenario_text

    parsed = parse_scenario_text(text)
    assert parsed.request is not None
    assert parsed.request.duration_days == days


@pytest.mark.parametrize(
    "text",
    [
        "静岡県浜松市で地震。職員5人、避難者300人、3日間",
        "静岡県浜松市で地震。5人の職員、避難者300人、3日間",
    ],
)
def test_the_evacuees_are_not_the_staff_written_first(text: str) -> None:
    """The staff count (`職員5人`, `5人の職員`) is not the number of evacuees (#695)."""
    from sheltersim.llm.region_prepare import parse_scenario_text

    parsed = parse_scenario_text(text)
    assert parsed.request is not None
    assert (parsed.request.evacuees, parsed.request.staff_count) == (300, 5)


def test_plain_toilets_are_not_read_as_accessible_toilets() -> None:
    """`トイレ10基` states no accessible toilet: the count stays at its default (#695)."""
    from sheltersim.llm.region_prepare import parse_scenario_text

    parsed = parse_scenario_text("静岡県浜松市で地震。トイレ10基、避難者300人、3日間")
    assert parsed.request is not None
    assert parsed.request.accessible_toilet_count == 1
    assert parsed.request.field_origins["accessible_toilet_count"] == "default"
    stated = parse_scenario_text("静岡県浜松市で地震。車いすトイレ2基、避難者300人、3日間")
    assert stated.request is not None
    assert stated.request.accessible_toilet_count == 2


@pytest.mark.parametrize(
    "text",
    [
        "秋田県秋田市で地震、300人、3日間",
        "埼玉県春日部市で洪水、200人が避難",
        "墨田区で豪雨による rainfall 被害、洪水、避難者50人、2日間",
        "flood IN Springfield. 5 people 1 day",
    ],
)
def test_the_season_is_not_read_from_place_names_or_other_words(text: str) -> None:
    """No season is stated in these texts: 秋田, 春日部, rainfall and Springfield are not one
    (#696)."""
    from sheltersim.llm.region_prepare import parse_scenario_text

    parsed = parse_scenario_text(text)
    assert parsed.request is not None
    assert parsed.request.season is None
    assert "season" not in parsed.request.field_origins


@pytest.mark.parametrize(
    ("text", "season"),
    [
        ("墨田区で猛暑。避難者35人、2日間。夏の午後。", "summer"),
        ("札幌市で大雪、避難者200名。冬季の夜。", "winter"),
        ("Flood in Sendai in late autumn, 30 people", "autumn"),
        ("Flood in Sendai, 30 people, fall", "autumn"),
    ],
)
def test_a_stated_season_is_read(text: str, season: str) -> None:
    from sheltersim.llm.region_prepare import parse_scenario_text

    parsed = parse_scenario_text(text)
    assert parsed.request is not None
    assert parsed.request.season == season
