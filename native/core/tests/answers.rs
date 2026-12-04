//! The Project routes' answers (#449; `sheltersim_core::answers`): the edges of the parts the
//! browser's Node tests and `tests/integration/test_project_answers.py` do not reach: a
//! StorageError's code, the query as `parse_qs` reads it, the route's ints, a POST's body, and a
//! stored Run of an older format as a refusal.

use sheltersim_core::answers::query::{route_int, Query};
use sheltersim_core::answers::records::{is_id, parse_record, RunFiles};
use sheltersim_core::answers::{check_fields, post_document, storage_code, Failure, Refusal};
use sheltersim_core::run_store::outdated;

#[test]
fn a_storage_error_s_code_is_its_leading_word() {
    assert_eq!(storage_code("pdf_invalid_scope: 範囲"), "pdf_invalid_scope");
    assert_eq!(storage_code("invalid artifact identifier"), "storage_conflict");
    assert_eq!(storage_code("a: one letter"), "storage_conflict");
    assert_eq!(storage_code("Upper: case"), "storage_conflict");
    assert_eq!(Refusal::storage("stale_or_foreign_cursor").body(), br#"{"code":"stale_or_foreign_cursor","error":"stale_or_foreign_cursor"}"#);
    assert_eq!(Refusal::invalid_request().body(), br#"{"error":"invalid project request"}"#);
}

#[test]
fn the_query_is_read_as_parse_qs_reads_it() {
    let query = Query::parse("?a=1&b=&c&a=%E3%81%82+x&d=%zz&=e&f=%E3%81");
    let fields: Vec<(&str, Vec<&str>)> = query.fields.iter().map(|(name, values)| (name.as_str(), values.iter().map(String::as_str).collect())).collect();
    assert_eq!(fields, vec![("a", vec!["1", "あ x"]), ("d", vec!["%zz"]), ("", vec!["e"]), ("f", vec!["\u{fffd}"])]);
    assert_eq!(query.one("a"), None);
    assert_eq!(query.one("d"), Some("%zz"));
    assert!(Query::parse("x").is_empty());
}

#[test]
fn a_route_s_int_is_the_server_s() {
    assert_eq!(route_int(" +1_0 ", "bad"), Ok(10));
    assert_eq!(route_int("-3", "bad"), Ok(-3));
    for text in ["", "1.5", "abc", "1e3", "99999999999999999999"] {
        assert_eq!(route_int(text, "bad"), Err(Refusal::storage("bad")), "{text}");
    }
}

fn refused<T: std::fmt::Debug>(result: Result<T, Failure>) -> (u16, String) {
    match result {
        Err(Failure::Refused(refusal)) => (refusal.status, refusal.error),
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_post_s_body_and_its_fields_are_checked_in_the_server_s_order() {
    assert_eq!(refused(post_document(None)), (409, "project request exceeds the body limit".to_owned()));
    assert_eq!(refused(post_document(Some(b"{bad"))), (400, "invalid project request".to_owned()));
    assert_eq!(refused(post_document(Some(b"[1]"))), (409, "project request must be an object".to_owned()));
    let document = post_document(Some(br#"{"a":1,"b":2}"#)).unwrap();
    assert!(check_fields(&document, &["a"], &["b"]).is_ok());
    assert_eq!(refused(check_fields(&document, &["a"], &[])), (409, "request fields do not match this operation".to_owned()));
    assert_eq!(refused(check_fields(&document, &["a", "b", "c"], &[])), (409, "request fields do not match this operation".to_owned()));
}

#[test]
fn records_and_ids_are_the_store_s() {
    assert!(is_id("a-1.b:c_d"));
    assert!(!is_id("../x") && !is_id("") && !is_id(".a") && !is_id(&"a".repeat(65)));
    assert!(parse_record(br#"{"schema_version":1.0}"#).is_ok());
    let refused = |bytes: &[u8]| match parse_record(bytes) {
        Err(Failure::Refused(refusal)) => refusal.error,
        other => panic!("{other:?}"),
    };
    assert_eq!(refused(b"{"), "saved artifact is missing or corrupt");
    assert_eq!(refused(b"\xff"), "saved artifact is missing or corrupt");
    assert_eq!(refused(br#"{"schema_version":2}"#), "unsupported saved artifact version; migration required");
    // A branch is found by its record's id; its folder's name is not checked.
    let files = RunFiles { run: Some(br#"{"schema_version":1}"#.to_vec()), branches: vec![] };
    match sheltersim_core::answers::records::branch_of("p", "r", &files, "../x") {
        Err(Failure::Refused(refusal)) => assert_eq!(refusal.error, "saved artifact is missing or corrupt"),
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_stored_run_of_an_older_format_is_refused() {
    match Failure::from(outdated("sheltersim-browser-run-v4")) {
        Failure::Refused(refusal) => {
            assert_eq!((refusal.status, refusal.code.as_deref()), (409, Some("stored_run_outdated")));
            assert!(refusal.error.starts_with("stored_run_outdated: "));
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_fork_s_outcome_is_the_server_s() {
    use sheltersim_core::answers::interventions::{created_outcome, failed_outcome};
    assert_eq!(created_outcome("c1", 400, "h"), br#"{"branch_id":"c1","minute":400,"state_hash":"h","status":"created"}"#);
    let refusal = Refusal::new(409, "source state changed; preview the intervention again", None);
    assert_eq!(
        failed_outcome(&refusal.error, Some(&refusal)),
        br#"{"code":"storage_conflict","error":"source state changed; preview the intervention again","status":"failed"}"#
    );
    assert_eq!(failed_outcome("EffectProgram could not be scheduled: x", None), br#"{"code":null,"error":"invalid project request","status":"failed"}"#);
    assert_eq!(failed_outcome("boom", None), br#"{"code":null,"error":"project operation failed","status":"failed"}"#);
}

#[test]
fn a_question_is_checked_before_its_branch() {
    use sheltersim_core::answers::questions::QuestionPlan;
    for body in
        [&br#"{"question":"   "}"#[..], br#"{"question":"x","extra":1}"#, br#"{"question":"x","minute":1.5}"#, br#"{"question":"x","demo_branch_id":"d"}"#]
    {
        assert_eq!(refused(QuestionPlan::new(Some(body), "p", "r", "b")), (400, "invalid project request".to_owned()), "{}", String::from_utf8_lossy(body));
    }
    let mut plan = QuestionPlan::new(Some(br#"{"question":"x","minute":5.0}"#), "p", "r", "b").unwrap();
    assert_eq!(refused(plan.check_branch(&RunFiles::default())), (409, "saved artifact is missing or corrupt".to_owned()));
}

#[test]
fn a_report_asks_for_the_analysis_only_where_its_request_does() {
    use sheltersim_core::answers::pdf::PdfPlan;
    let branch = br#"{"schema_version":1,"run_id":"r","branch_id":"main","fork_minute":0,"computed_until":10,"checkpoint_hash":"h","status":"completed"}"#;
    let files = RunFiles { run: Some(br#"{"schema_version":1,"run_id":"r"}"#.to_vec()), branches: vec![("main".to_owned(), branch.to_vec())] };
    let plan = |body: &str| PdfPlan::new("p", "r", Some(body.as_bytes()), &files);
    // Left out or false, the analysis is not asked (#582): no link is needed.
    for body in [r#"{"branch_ids":["main"],"minute":5}"#, r#"{"branch_ids":["main"],"minute":5,"analysis":false}"#] {
        let plan = plan(body).unwrap();
        assert!(!plan.analysis_asked() && plan.check_link(false).is_ok(), "{body}");
    }
    let asked = plan(r#"{"branch_ids":["main"],"minute":5,"analysis":true}"#).unwrap();
    assert!(asked.analysis_asked() && asked.check_link(true).is_ok());
    let (status, error) = refused(asked.check_link(false));
    assert!(status == 409 && error.starts_with("pdf_analysis_offline: "), "{error}");
    for value in ["null", "1", "\"true\""] {
        let (status, error) = refused(plan(&format!(r#"{{"branch_ids":["main"],"minute":5,"analysis":{value}}}"#)));
        assert!(status == 409 && error.starts_with("pdf_invalid_analysis: "), "{value}: {error}");
    }
}

/// A typed program (#584) with an effect the checks refuse on every world (parameters past the
/// catalog's range, missing, a float or of another operator, people's contexts, an operator the
/// catalog does not list) is refused as the docs say any program the contract refuses is
/// (docs/api-reference.md): 400 `invalid_effect_program`, with which effect and why, as a
/// malformed one (an empty effect id) is. It is not the checks' `Unsupported` (the server's 500,
/// #644).
#[test]
fn a_typed_program_the_checks_refuse_on_every_world_is_a_400_invalid_effect_program() {
    use serde_json::{json, Value};
    use sheltersim_core::answers::interventions::PreviewPlan;
    use sheltersim_core::plain::PlainRun;

    let data = |name: &str| std::fs::read(format!("{}/tests/data/{name}.json", env!("CARGO_MANIFEST_DIR"))).unwrap();
    let mut run = PlainRun::of_worlds_json(&data("programs"), "operations").unwrap();
    while run.minute().unwrap() < 10 {
        run.step().unwrap();
    }
    let branch = br#"{"schema_version":1,"run_id":"r","branch_id":"main","fork_minute":0,"computed_until":20,"checkpoint_hash":"h","status":"completed"}"#;
    let files = RunFiles { run: Some(br#"{"schema_version":1,"run_id":"r"}"#.to_vec()), branches: vec![("main".to_owned(), branch.to_vec())] };
    let program = |effect_id: &str, op: &str, parameters: Value| {
        json!({
            "schema_version": 1,
            "program_id": "manual-x",
            "narrative": "トイレを増やす",
            "source_text": "トイレを増やす",
            "simulation_start_minute": 10,
            "effects": [{
                "effect_id": effect_id,
                "op": op,
                "target_selector": {"kind": "zone", "target_id": "sleeping"},
                "start_minute": 10,
                "end_minute": null,
                "parameters": parameters,
                "units": "toilet_stall",
                "source_id": "screen-builder-v1",
                "policy_dependencies": [],
                "reversible": true,
            }],
            "support_mode": "native",
            "compiler_provenance": {"compiler_kind": "manual", "compiler_version": "screen-builder-v1"},
        })
    };
    let mut preview = |program: Value| {
        let body = serde_json::to_vec(&json!({"minute": 10, "program": program})).unwrap();
        PreviewPlan::new(Some(&body), "p", "r", &files, "main").unwrap().answer(&mut run, "0123456789abcdef0123456789abcdef")
    };
    // Within the catalog's range (1..=20): previewed.
    assert!(preview(program("effect-1", "add_toilet", json!({"count": 20}))).is_ok());
    // An operator the registry does not hold is an issue of the checks, as it was: previewed.
    assert!(preview(program("effect-1", "open_a_window", json!({"count": 2}))).is_ok());
    // A malformed program: 400 invalid_effect_program.
    match preview(program("", "add_toilet", json!({"count": 2}))) {
        Err(Failure::Refused(refusal)) => assert_eq!((refusal.status, refusal.code.as_deref()), (400, Some("invalid_effect_program"))),
        other => panic!("empty effect_id: {other:?}"),
    }
    for (op, parameters, reason) in [
        ("add_toilet", json!({"count": 30}), "parameters are not add_toilet's: count is not an integer from 1 to 20"),
        ("add_toilet", json!({}), "parameters are not add_toilet's: count is missing"),
        ("add_toilet", json!({"count": 2.0}), "parameters are not add_toilet's: count is not an integer from 1 to 20"),
        ("add_toilet", json!({"count": 2, "units": 1}), "parameters are not add_toilet's: 'units' is not one of them"),
        ("water_outage", json!({"outage": false}), "parameters are not water_outage's: outage is not true"),
        (
            "add_evacuees",
            json!({"count": 2, "person_context_overrides": [{}]}),
            "gives people's contexts (person_context_overrides), which the core does not check",
        ),
        ("set_temperature", json!({"count": 2}), "uses the operator 'set_temperature', which the core does not schedule"),
    ] {
        match preview(program("effect-1", op, parameters.clone())) {
            Err(Failure::Refused(refusal)) => assert_eq!(
                (refusal.status, refusal.code.as_deref(), refusal.error.as_str()),
                (400, Some("invalid_effect_program"), format!("invalid EffectProgram: effect 'effect-1' {reason}").as_str()),
                "{op} {parameters}"
            ),
            other => panic!("{op} {parameters}: {other:?}"),
        }
    }
}

// ---- A comparison's shared origin (frames.rs `Comparison::of_receipts`) ----------------------------

use sheltersim_core::answers::frames::{Comparison, Receipt};

fn receipt(branch_id: &str, minute: i64, state_hash: &str, checkpoint_hash: &str) -> Receipt {
    Receipt { branch_id: branch_id.to_owned(), minute, state_hash: state_hash.to_owned(), checkpoint_hash: Some(checkpoint_hash.to_owned()) }
}

fn paired(ids: &[&str], receipts: Vec<Option<Receipt>>) -> bool {
    Comparison::of_receipts(ids.iter().map(|id| (*id).to_owned()).collect(), (120, 150), receipts).paired
}

/// main → c1 forked at 40 → c2 forked from c1 at 120: whether the two share an origin does not
/// depend on the order the caller names them in (`branch_ids=c1,c2` and `c2,c1`, #651).
#[test]
fn a_parent_and_its_child_share_an_origin_in_either_order() {
    let c1 = receipt("main", 40, "s-main-40", "h-main");
    let c2 = receipt("c1", 120, "s-c1-120", "h-c1");
    let child_first = paired(&["c2", "c1"], vec![Some(c2.clone()), Some(c1.clone())]);
    let parent_first = paired(&["c1", "c2"], vec![Some(c1), Some(c2)]);
    assert_eq!(parent_first, child_first, "shared_origin depends on branch_ids' order: c1,c2 = {parent_first}, c2,c1 = {child_first}");
}

/// main → c1 forked at 40, main computed on, c3 forked at 40 again: the two siblings' receipts name
/// the same branch, minute and state; only the parent's head at the time of the fork differs (#651).
#[test]
fn siblings_forked_at_the_same_parent_state_share_an_origin() {
    let c1 = receipt("main", 40, "a5d9789d", "1d4ac9d2");
    let c3 = receipt("main", 40, "a5d9789d", "aa93c7cb");
    assert!(paired(&["c1", "c3"], vec![Some(c1), Some(c3)]), "siblings forked from main at 40 with the same state_hash are not paired");
}

/// The conversations answer names no route to its branch's older turns: it pointed to
/// `history?kind=conversations`, which `history` refuses (`browser_unsupported`) as it answers
/// `kind=kpis` and `kind=summary` only (docs/api-reference.md, #678).
#[test]
fn the_conversations_answer_points_to_no_route_history_refuses() {
    use sheltersim_core::answers::history::HistoryPlan;
    use sheltersim_core::answers::routes::conversations_answer;

    let answer: serde_json::Value = serde_json::from_slice(&conversations_answer(&[]).unwrap()).unwrap();
    assert_eq!(answer, serde_json::json!({"coverage": "latest_100_turns", "turns": []}));
    let branch = br#"{"branch_id":"main","checkpoint_hash":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","computed_until":45,"fork_minute":0,"parent_branch_id":null,"run_id":"r","schema_version":1,"status":"completed"}
"#;
    for kind in ["kpis", "summary"] {
        let query = format!("kind={kind}&start=0&end=45");
        assert!(HistoryPlan::new(&query, "sample", "r", "main", Some(branch)).is_ok(), "{kind}");
    }
    match HistoryPlan::new("kind=conversations&start=0&end=45", "sample", "r", "main", Some(branch)) {
        Err(Failure::Refused(refusal)) => assert!(String::from_utf8_lossy(&refusal.body()).contains("browser_unsupported")),
        _ => panic!("history of kind conversations is answered"),
    }
}
