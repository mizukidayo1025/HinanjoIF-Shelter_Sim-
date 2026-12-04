//! The offline intervention compiler (#303): `sheltersim_core::interpret::compile_offline` answers
//! each request of `tests/data/offline_interpreter.json` with the bytes whose sha256 the file
//! records, or refuses it (`Error::Value`) where the file records `invalid`. The values were
//! recorded before #430 and pin the core's output now.

use std::fs;

use serde_json::{json, Value};
use sheltersim_core::checkpoint::sha256_hex;
use sheltersim_core::error::Error;
use sheltersim_core::interpret::compile_offline;

#[test]
fn offline_answers_are_the_recorded_ones() {
    let bytes = fs::read(format!("{}/tests/data/offline_interpreter.json", env!("CARGO_MANIFEST_DIR"))).unwrap();
    let fixture: Value = serde_json::from_slice(&bytes).unwrap();
    let mut failures = Vec::new();
    let cases = fixture["cases"].as_array().unwrap();
    for case in cases {
        let request = json!({
            "text": case["text"],
            "branch_id": case["branch_id"],
            "selected_minute": case["minute"],
            "scenario_summary": fixture["summaries"][case["summary"].as_str().unwrap()],
        });
        let expected = case["answer"].as_str().unwrap();
        let got = match compile_offline(&serde_json::to_vec(&request).unwrap()) {
            Ok(body) => sha256_hex(&body),
            Err(Error::Value(_)) => "invalid".to_owned(),
            Err(error) => format!("error: {error}"),
        };
        if got != expected {
            let shown =
                compile_offline(&serde_json::to_vec(&request).unwrap()).map(|body| String::from_utf8(body).unwrap()).unwrap_or_else(|error| error.to_string());
            failures.push(format!("{} / {:?}: expected {expected}, got {got}\n  {shown}", case["summary"], case["text"]));
        }
    }
    assert!(failures.is_empty(), "{} of {} differ:\n{}", failures.len(), cases.len(), failures.join("\n"));
}

/// The redaction of a draft's text (`safe_document`'s, in `storage.projects`) and the question a
/// result question stores (#306, #308) are the recorded ones.
#[test]
fn redaction_and_questions_are_the_recorded_ones() {
    let bytes = fs::read(format!("{}/tests/data/offline_interpreter.json", env!("CARGO_MANIFEST_DIR"))).unwrap();
    let fixture: Value = serde_json::from_slice(&bytes).unwrap();
    for item in fixture["safety"].as_array().unwrap() {
        let text = item["text"].as_str().unwrap();
        assert_eq!(sheltersim_core::interpret::redacts(text).unwrap(), item["redacts"].as_bool().unwrap(), "{text:?}");
        assert_eq!(sheltersim_core::interpret::question_text(text).unwrap(), item["question"].as_str().unwrap(), "{text:?}");
        let document = serde_json::to_vec(&json!({"a": [1, {"b": text}]})).unwrap();
        assert_eq!(sheltersim_core::interpret::document_redacts(&document).unwrap(), item["redacts"].as_bool().unwrap());
    }
    let merged = sheltersim_core::interpret::merge_objects(br#"{"b":0.0,"a":1}"#, br#"{"c":[1.0],"a":2}"#).unwrap();
    assert_eq!(merged, br#"{"a":2,"b":0.0,"c":[1.0]}"#);
}

/// A comparison's differences keep the types: int minus int is an int, anything with a float a
/// float, written as Python's `repr` writes it; a KPI that is not a number in both is left out.
#[test]
fn kpi_differences_keep_ints_and_floats() {
    let base = br#"{"kpis":{"a":3,"b":1.5,"c":2,"d":0.1,"e":true,"f":"x","g":1,"h":1.0},"x":1}"#;
    let other = br#"{"kpis":{"a":5,"b":2.5,"c":2.5,"d":0.3,"e":false,"f":"y","h":3}}"#;
    let got = sheltersim_core::interpret::kpi_differences(base, other).unwrap();
    assert_eq!(String::from_utf8(got).unwrap(), r#"{"a":2,"b":1.0,"c":0.5,"d":0.19999999999999998,"h":2.0}"#);
}

#[test]
fn a_pdf_paragraph_s_issue_is_the_first_text_refused() {
    use sheltersim_core::interpret::{pdf_prose_issue, PDF_UNSUPPORTED_WORDS};
    // The words the analysis's rules name (#608) are each refused, inside any phrase.
    for word in PDF_UNSUPPORTED_WORDS {
        let text = format!("避難所の記録では{word}ように見えると考えられます。");
        assert_eq!(pdf_prose_issue(&text).unwrap().as_deref(), Some(word), "{word}");
    }
    assert_eq!(pdf_prose_issue("最初に発生した時刻は読み取れないと考えられます。").unwrap().as_deref(), Some("発生した"));
    assert_eq!(pdf_prose_issue("待機が3人を超えた可能性があります。").unwrap().as_deref(), Some("3"));
    assert_eq!(pdf_prose_issue("「待機」が続いた可能性があります。").unwrap().as_deref(), Some("「"));
    assert_eq!(pdf_prose_issue("plain ascii only").unwrap().as_deref(), Some(""));
    assert_eq!(pdf_prose_issue("待機と支援需要を合わせて確認する必要があると考えられます。").unwrap(), None);
}

/// The offline answer for one text at a minute, against one of the fixture's summaries.
fn offline_answer(summary: &Value, text: &str, minute: i64) -> Value {
    let request = json!({"text": text, "branch_id": "main", "selected_minute": minute, "scenario_summary": summary});
    serde_json::from_slice(&compile_offline(&serde_json::to_vec(&request).unwrap()).unwrap()).unwrap()
}

fn fixture_summary(name: &str) -> Value {
    let bytes = fs::read(format!("{}/tests/data/offline_interpreter.json", env!("CARGO_MANIFEST_DIR"))).unwrap();
    let fixture: Value = serde_json::from_slice(&bytes).unwrap();
    fixture["summaries"][name].clone()
}

/// Each effect of a compiled answer as (operator, its count or units, start, end); the status and
/// the limitations where the answer holds no plan.
fn effects_of(answer: &Value) -> std::result::Result<Vec<(String, i64, i64, Option<i64>)>, String> {
    let Some(effects) = answer["draft_plan"]["effects"].as_array() else {
        return Err(format!("{} {} {}", answer["status"], answer["questions"], answer["limitations"]));
    };
    Ok(effects
        .iter()
        .map(|effect| {
            let parameters = &effect["parameters"];
            let count = parameters["count"].as_i64().or(parameters["units"].as_i64()).unwrap_or(0);
            (effect["op"].as_str().unwrap().to_owned(), count, effect["start_minute"].as_i64().unwrap(), effect["end_minute"].as_i64())
        })
        .collect())
}

/// A count in kanji is read as its number (二十五 is 25, 一〇 is 10) and checked against the
/// operator's limit; kanji that are no number refuse the request. Neither becomes 1 (#659).
#[test]
fn a_kanji_count_is_its_number_or_refused() {
    let summary = fixture_summary("parser");
    let staff = |count: i64| Ok(vec![("add_staff".to_owned(), count, 60, None)]);
    assert_eq!(effects_of(&offline_answer(&summary, "スタッフを二十人追加", 60)), staff(20));
    assert_eq!(effects_of(&offline_answer(&summary, "スタッフを二十五人追加", 60)), staff(25));
    assert_eq!(effects_of(&offline_answer(&summary, "スタッフを一〇人追加", 60)), staff(10));
    assert_eq!(effects_of(&offline_answer(&summary, "三十五人のスタッフを追加", 60)), staff(35));
    assert_eq!(effects_of(&offline_answer(&summary, "スタッフを十人追加", 60)), staff(10));
    // Past the limit as its digits are (トイレを30基追加), and kanji that are no number.
    for text in ["トイレを二十一基追加", "トイレを二十三十基追加", "トイレを十〇基追加"] {
        let answer = offline_answer(&summary, text, 60);
        assert_eq!(answer["status"], "not_simulatable", "{text}: {answer}");
        assert!(answer["limitations"][0].as_str().unwrap().contains("トイレの数は1以上20以下で指定してください。"), "{text}: {answer}");
    }
}

/// A clock time right after the noun (`7時`, `8pm`, `午後2時`) is the time, not the count (#659).
#[test]
fn a_clock_time_after_the_noun_is_not_the_count() {
    let summary = fixture_summary("parser");
    for (text, expected) in [
        ("スタッフを7時に3人追加", ("add_staff", 3, 420)),
        ("トイレを10時に2基追加", ("add_toilet", 2, 600)),
        ("スタッフを 8pm に3人追加", ("add_staff", 3, 1200)),
        ("スタッフを午後2時に3人追加", ("add_staff", 3, 840)),
        ("スタッフを7時に追加", ("add_staff", 1, 420)),
    ] {
        let (op, count, start) = expected;
        assert_eq!(effects_of(&offline_answer(&summary, text, 60)), Ok(vec![(op.to_owned(), count, start, None)]), "{text}");
    }
}

/// A zone the text names as the target (`zone_id: staff`, as the screen's candidate button writes
/// it, or トイレゾーン for the zone named トイレ) is not an operator's word: the plan holds only
/// what the request adds (#660).
#[test]
fn a_zone_named_as_the_target_adds_no_operator() {
    let summary = fixture_summary("generated");
    for (text, expected) in [
        ("トイレゾーンにスタッフを2人追加", ("add_staff", 2, "toilet")),
        ("トイレを2基追加\nzone_id: staff", ("add_toilet", 2, "staff")),
        ("スタッフを3人追加\nzone_id: toilet", ("add_staff", 3, "toilet")),
        ("zone toilet add 3 staff", ("add_staff", 3, "toilet")),
    ] {
        let answer = offline_answer(&summary, text, 0);
        let effects = answer["draft_plan"]["effects"].as_array().unwrap_or_else(|| panic!("{text}: {answer}"));
        let got: Vec<(&str, i64, &str)> = effects
            .iter()
            .map(|effect| {
                (effect["op"].as_str().unwrap(), effect["parameters"]["count"].as_i64().unwrap(), effect["target_selector"]["target_id"].as_str().unwrap())
            })
            .collect();
        assert_eq!(got, [expected], "{text}");
        assert_eq!(answer["support_mode"], "native", "{text}");
    }
    // The zone's word is still an operator's where the request adds it.
    let answer = offline_answer(&summary, "トイレゾーンにトイレを2基とスタッフを1人追加", 0);
    let ops: Vec<&str> = answer["draft_plan"]["effects"].as_array().unwrap().iter().map(|effect| effect["op"].as_str().unwrap()).collect();
    assert_eq!(ops, ["add_toilet", "add_staff"]);
}

/// A text with two Days (a range between them, or a Day for each of two effects) asks for one Day
/// an effect, whatever times it holds: the second Day is not dropped (#661).
#[test]
fn two_days_in_a_text_are_asked_about() {
    let summary = fixture_summary("multi_operational");
    for text in [
        "2日目から4日目までtoilet_1が故障",
        "Day 2 10:00 から Day 3 まで toilet_1 outage",
        "Day 2 14:00 toilet_1 outage, Day 3 add 2 staff",
        "Day 2 10:00 から Day 3 12:00 まで toilet_1 outage",
    ] {
        let answer = offline_answer(&summary, text, 0);
        assert_eq!(answer["status"], "clarification_required", "{text}: {answer}");
        assert!(answer["draft_plan"].is_null(), "{text}");
        assert!(answer["questions"][0].as_str().unwrap().contains("Day"), "{text}: {answer}");
    }
    // One Day with a range of times is still a window.
    assert_eq!(
        effects_of(&offline_answer(&summary, "Day 2 10:00から12:00まで toilet_1 outage", 0)),
        Ok(vec![("facility_outage".to_owned(), 1, 2040, Some(2160))])
    );
}

/// A length of time (2時間, 30分間, 2 hours) is no clock time: the request asks for the start and
/// the end, and starts nothing at 2:00 or at the selected minute with no end (#662).
#[test]
fn a_length_of_time_is_asked_about() {
    let summary = fixture_summary("parser");
    for text in ["toilet-1を2時間停止", "toilet-1を30分間停止", "9時から2時間 toilet-1 を停止", "toilet-1 outage for 2 hours", "2時間後にtoilet-1が故障"]
    {
        let answer = offline_answer(&summary, text, 10);
        assert_eq!(answer["status"], "clarification_required", "{text}: {answer}");
        assert!(answer["questions"][0].as_str().unwrap().contains("時間の長さ"), "{text}: {answer}");
    }
    // A clock time beside it is read as before.
    assert_eq!(effects_of(&offline_answer(&summary, "2時にtoilet-1を停止", 10)), Ok(vec![("facility_outage".to_owned(), 1, 120, None)]));
}

/// A clock time that cannot be (24:00, 17:60, 25時, 13pm) refuses the request; it is not dropped
/// in favour of the selected minute or of the Day's 0:00 (#662).
#[test]
fn an_impossible_clock_time_is_refused() {
    let summary = fixture_summary("parser");
    for text in [
        "24:00 toilet-2 outage",
        "17:60 toilet-2 outage",
        "25:00 toilet-2 outage",
        "25時にtoilet-2が故障",
        "13pm toilet-2 outage",
        "Day 2 24:00 toilet-2 outage",
        "22:00から24:00まで toilet-2 outage",
    ] {
        let answer = offline_answer(&summary, text, 10);
        assert_eq!(answer["status"], "not_simulatable", "{text}: {answer}");
        assert!(answer["limitations"][0].as_str().unwrap().contains("時刻は0:00から23:59で指定してください。"), "{text}: {answer}");
    }
    // Times another form reads are read as before: 午前0時 and 午後13時 by their hour.
    for (text, start) in
        [("14:00 toilet-2 outage", 840), ("午前0時30分にtoilet-2が故障", 30), ("午後13時にtoilet-2が故障", 780), ("23:59 toilet-2 outage", 1439)]
    {
        assert_eq!(effects_of(&offline_answer(&summary, text, 10)), Ok(vec![("facility_outage".to_owned(), 1, start, None)]), "{text}");
    }
}

/// A zone ID with capitals (`HallB`; an ID may hold `[A-Za-z0-9]`) is the zone the text names with
/// `zone <ID>` or `zone_id: <ID>`, as it is where the text gives the ID alone (#663).
#[test]
fn an_explicit_zone_id_with_capitals_names_the_zone() {
    let mut summary = fixture_summary("shelter");
    for zone in summary["zones"].as_array_mut().unwrap() {
        if zone["id"] == "sleeping" {
            zone["id"] = json!("HallB");
        }
    }
    for text in ["HallB にスタッフを3人追加", "zone HallB にスタッフを3人追加", "zone_id: HallB スタッフを3人追加", "スタッフを3人追加\nzone_id: HallB"]
    {
        let answer = offline_answer(&summary, text, 60);
        assert_eq!(answer["draft_plan"]["effects"][0]["target_selector"]["target_id"], "HallB", "{text}: {answer}");
    }
    // An ID no zone has is refused as before, and two zones whose IDs differ in case only are asked about.
    let answer = offline_answer(&summary, "zone_id: HallC スタッフを3人追加", 60);
    assert!(answer["limitations"][0].as_str().unwrap().contains("指定したZone ID hallc はシナリオにありません。"), "{answer}");
    summary["zones"].as_array_mut().unwrap()[0]["id"] = json!("hallb");
    let answer = offline_answer(&summary, "zone_id: HallB スタッフを3人追加", 60);
    assert_eq!(answer["status"], "clarification_required", "{answer}");
    assert_eq!(answer["choices"], json!(["hallb", "HallB"]));
}
