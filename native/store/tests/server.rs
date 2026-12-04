//! What the local and VM servers read and write through the store (#427): the files the core's
//! answers read, the statuses of a Run computed on several branches at once, a Run the Python
//! server stored before #427, and a Project carried in one bundle.

use std::fs;

use serde_json::Value;
use sheltersim_core::checkpoint::sha256_hex;
use sheltersim_store::bundle::{BUNDLE_FORMAT, BUNDLE_VERSION};
use sheltersim_store::quota::CAPACITY_EXCEEDED;
use sheltersim_store::records::{Branch, NewRun, ProjectFiles};

use crate::support::{engine, make_browser_runs, store_with_run, TempDir};

fn status(record: &serde_json::Map<String, Value>) -> Option<&str> {
    record.get("status").and_then(Value::as_str)
}

#[test]
fn the_files_an_answer_reads_are_listed_by_folder_and_a_journal_up_to_its_last_whole_line() {
    let dir = TempDir::new("server-listing");
    let made = make_browser_runs(dir.path(), ProjectFiles::new(dir.path(), None).unwrap());
    let files = &made.files;
    let projects: Vec<String> = files.projects_listing().unwrap().into_iter().map(|(name, _)| name).collect();
    assert!(projects.contains(&"p1".to_owned()));
    let (run, branches) = files.run_listing("p1", "r-sample").unwrap();
    assert_eq!(run.unwrap(), fs::read(dir.path().join("p1/runs/r-sample/run.json")).unwrap());
    assert_eq!(branches.iter().map(|(name, _)| name.as_str()).collect::<Vec<_>>(), ["main"]);
    // An id that is not an identifier names no file.
    assert_eq!(files.run_listing("p1", "../r-sample").unwrap(), (None, Vec::new()));
    assert_eq!(files.run_file("p1", "nope", "run.json").unwrap(), None);
    let (project, scenarios, runs) = files.project_listing("p1", true).unwrap();
    assert!(project.is_some());
    assert_eq!(scenarios[0].0, "trial");
    assert_eq!(scenarios[0].1.iter().map(|(name, _)| name.as_str()).collect::<Vec<_>>(), ["v1.json", "v1.scenario.json"]);
    assert_eq!(runs.iter().map(|(name, _, _)| name.as_str()).collect::<Vec<_>>(), ["r-sample", "run-browser-compute", "run-stopped"]);
    assert!(files.project_listing("p1", false).unwrap().1.is_empty());

    // A writer may be appending: a line cut short is not read.
    let journal = dir.path().join("p1/runs/r-sample/branches/main/journal.jsonl");
    let whole = fs::read(&journal).unwrap();
    fs::write(&journal, [whole.as_slice(), b"{\"kind\":\"sav"].concat()).unwrap();
    assert_eq!(files.branch_file("p1", "r-sample", "main", "journal.jsonl").unwrap().unwrap(), whole);

    files.keep_report("p1", "r-sample", "main", b"{\"status\":\"x\"}\n").unwrap();
    assert_eq!(files.branch_file("p1", "r-sample", "main", "report.json").unwrap().unwrap(), b"{\"status\":\"x\"}\n");
    assert!(files.keep_report("p1", "r-sample", "nope", b"{}").is_err());
    files.keep_draft("p1", "d1", b"{}").unwrap();
    assert_eq!(files.draft("p1", "d1").unwrap().unwrap(), b"{}");
    assert_eq!(files.draft("p1", "d2").unwrap(), None);

    let reader = files.reader("p1", "r-sample", "main").unwrap();
    let pieces = reader.sample_pieces().unwrap();
    assert_eq!(pieces[0].0, "sample_tables");
    assert!(pieces[1..].iter().all(|(kind, _)| *kind == "sample_block" || *kind == "sample_tables"));
    assert!(reader.end_samples().unwrap() > 0);
}

#[test]
fn a_run_is_running_while_any_of_its_branches_computes() {
    let dir = TempDir::new("server-statuses");
    let made = make_browser_runs(dir.path(), ProjectFiles::new(dir.path(), None).unwrap());
    let files = &made.files;
    let fixture: Value = serde_json::from_slice(&crate::support::data("interventions.json")).unwrap();
    let (project, run) = (fixture["run"]["project_id"].as_str().unwrap(), fixture["run"]["run_id"].as_str().unwrap());
    files.set_branch_status(project, run, "main", "running", None).unwrap();
    files.set_branch_status(project, run, "c1", "running", None).unwrap();
    assert_eq!(status(&files.run_record(project, run).unwrap()), Some("running"));
    let record = files.set_branch_status(project, run, "c1", "paused", None).unwrap();
    assert_eq!(status(&record), Some("paused"));
    assert_eq!(status(&files.run_record(project, run).unwrap()), Some("running"));
    files.set_branch_status(project, run, "main", "completed", Some("paused")).unwrap();
    assert_eq!(status(&files.run_record(project, run).unwrap()), Some("paused"));
    assert_eq!(files.set_branch_status(project, run, "main", "lost", None).unwrap_err().to_string(), "unsupported run status");
}

/// A branch's status and its Run's are two writes, and the second may not be done (the writer
/// killed between them; here, the store's limit refusing it). What is left is a branch `running`
/// under a Run that is not, which the next start's recovery makes `interrupted`, and never a Run
/// `running` none of whose branches is, which nothing recovers and cannot be deleted (#650).
#[test]
fn a_status_half_written_leaves_a_branch_running_that_recovery_interrupts() {
    let record = |files: &ProjectFiles| {
        (status(&files.run_record("p", "r").unwrap()).map(str::to_owned), status(&files.branch_record("p", "r", "main").unwrap()).map(str::to_owned))
    };
    let both = |run: &str, branch: &str| (Some(run.to_owned()), Some(branch.to_owned()));
    // Where the computation starts (the branch first) and where it ends (the Run first).
    for (from, to, left) in [("paused", "running", both("paused", "running")), ("running", "completed", both("completed", "running"))] {
        let dir = TempDir::new("server-status-half");
        let files = store_with_run(dir.path(), None);
        files.write_branch("p", "r", &Branch { branch_id: "main".to_owned(), ..Branch::default() }).unwrap();
        files.set_branch_status("p", "r", "main", from, None).unwrap();
        assert_eq!(record(&files), both(from, from));
        // Room for the first record written with the longer status, not for the second.
        let room = (to.len() - from.len()) as u64;
        let limited = ProjectFiles::new(dir.path(), Some(files.usage().unwrap().bytes + room)).unwrap();
        assert_eq!(limited.set_branch_status("p", "r", "main", to, None).unwrap_err().to_string(), CAPACITY_EXCEEDED);
        assert_eq!(record(&files), left, "{from} to {to}");
        // The next start.
        assert_eq!(files.recover_interrupted().unwrap(), [("p".to_owned(), "r".to_owned(), "main".to_owned())], "{from} to {to}");
        assert_eq!(record(&files), both("interrupted", "interrupted"));
        let (run, branches) = files.run_listing("p", "r").unwrap();
        let listed = sheltersim_core::answers::records::RunFiles { run, branches };
        assert!(sheltersim_core::answers::routes::delete_answer("p", "r", Some(br#"{"confirmation":"r"}"#), false, &listed).is_ok(), "{from} to {to}");
    }
}

#[test]
fn a_run_the_python_server_stored_before_427_is_refused_as_an_older_format() {
    let dir = TempDir::new("server-python-run");
    let files = ProjectFiles::new(dir.path(), None).unwrap();
    files.create_project("p").unwrap();
    let scenario = br#"{"duration_minutes":60,"id":"s","seed":1}"#;
    files.save_scenario("p", scenario, &sha256_hex(scenario)).unwrap();
    let engine = engine();
    let run = NewRun {
        run_id: "r",
        scenario_id: "s",
        scenario_version: 1,
        seed: 1.into(),
        model_versions: &engine,
        evidence: br#"{"schema_version":1}"#,
        created_at: "2026-11-15T01:30:00Z",
    };
    files.create_run("p", &run).unwrap();
    // The Python server's Run: its Checkpoints beside the records, a branch's pointer, no journal.
    fs::create_dir_all(dir.path().join("p/runs/r/checkpoints")).unwrap();
    let hash = "a".repeat(64);
    files.write_branch("p", "r", &Branch { branch_id: "main".to_owned(), computed_until: Some(30), checkpoint_hash: Some(hash), ..Branch::default() }).unwrap();
    let error = files.reader("p", "r", "main").err().unwrap().to_string();
    assert!(error.starts_with("stored_run_outdated: "), "{error}");
    assert!(error.contains("Python の Checkpoint"), "{error}");
    let lease = files.claim_branch("p", "r", "main").unwrap();
    assert!(files.go_on(&lease, "p", "r", "main", 60).err().unwrap().to_string().starts_with("stored_run_outdated: "));
}

/// A bundle's manifest and entries, read back.
fn read_bundle(bundle: &[u8]) -> (Value, Vec<(String, Vec<u8>)>) {
    assert_eq!(&bundle[..16], b"\x89SHELTERSIM-PRJ\n");
    assert_eq!(u32::from_be_bytes(bundle[16..20].try_into().unwrap()), BUNDLE_VERSION);
    let length = u32::from_be_bytes(bundle[20..24].try_into().unwrap()) as usize;
    let manifest = &bundle[56..56 + length];
    let digest: String = bundle[24..56].iter().map(|byte| format!("{byte:02x}")).collect();
    assert_eq!(digest, sha256_hex(manifest));
    let manifest: Value = serde_json::from_slice(manifest).unwrap();
    let mut at = 56 + length;
    let mut entries = Vec::new();
    for entry in manifest["entries"].as_array().unwrap() {
        let end = at + entry["length"].as_u64().unwrap() as usize;
        assert_eq!(sha256_hex(&bundle[at..end]), entry["sha256"].as_str().unwrap());
        entries.push((entry["path"].as_str().unwrap().to_owned(), bundle[at..end].to_vec()));
        at = end;
    }
    assert_eq!(at, bundle.len());
    (manifest, entries)
}

#[test]
fn a_bundle_carries_a_projects_records_and_stored_runs_but_not_the_servers_own_files() {
    let dir = TempDir::new("server-bundle");
    let made = make_browser_runs(dir.path(), ProjectFiles::new(dir.path(), None).unwrap());
    let files = &made.files;
    let folder = dir.path().join("p1");
    // With what the server keeps of a PDF report made with an LLM, and of its usage accounts'
    // audit (#647).
    let key = "a".repeat(64);
    let (report, attempt) = (format!("runs/r-sample/pdf-reports/{key}.json"), format!("runs/r-sample/pdf-attempts/{key}.json"));
    for own in [
        "preparation.json",
        "drafts/d1.json",
        "usage/a.json",
        "usage-audit/a.json",
        "runs/r-sample/usage.json",
        "runs/r-sample/llm.json",
        "runs/r-sample/worker-lock",
        &report,
        &attempt,
    ] {
        fs::create_dir_all(folder.join(own).parent().unwrap()).unwrap();
        fs::write(folder.join(own), b"{}").unwrap();
    }
    fs::write(folder.join("runs/r-sample/branches/main/worker-lock"), b"").unwrap();
    let source = serde_json::json!({"tool": "test"});
    let bundle = files.export_project("p1", &source).unwrap();
    let (manifest, entries) = read_bundle(&bundle);
    assert_eq!((manifest["format"].as_str(), manifest["version"].as_u64()), (Some(BUNDLE_FORMAT), Some(BUNDLE_VERSION.into())));
    assert_eq!((manifest["project_id"].as_str(), &manifest["source"]), (Some("p1"), &source));
    let paths: Vec<&str> = entries.iter().map(|(path, _)| path.as_str()).collect();
    assert_eq!(paths[0], "project.json");
    for path in &paths {
        assert!(
            !path.contains("worker-lock") && !path.contains("usage") && !path.contains("llm.json") && !path.contains("pdf-") && !path.starts_with("drafts"),
            "{path}"
        );
        assert_eq!(entries.iter().find(|(each, _)| each == path).unwrap().1, fs::read(folder.join(path)).unwrap());
    }
    for path in [
        "scenarios/trial/v1.json",
        "scenarios/trial/v1.scenario.json",
        "runs/r-sample/run.json",
        "runs/r-sample/evidence.json",
        "runs/r-sample/branches/main/journal.jsonl",
        "runs/r-sample/branches/main/data.pack",
        "runs/r-sample/branches/main/branch.json",
    ] {
        assert!(paths.contains(&path), "{path}");
    }
    // A file a bundle does not hold is refused, as the browser refuses it.
    fs::write(folder.join("runs/r-sample/notes.txt"), b"").unwrap();
    let error = files.export_project("p1", &source).unwrap_err().to_string();
    assert_eq!(error, "bundle_invalid: runs/r-sample/notes.txt: a file a bundle does not hold");
}

/// A Run just created (`POST {project}/runs`: the Run's record, then its branch `main` at minute 0
/// by `Procedure::start`, as the browser's and the servers' routes do) answers `GET runs/{run}`
/// with the Run `queued` and its branch without a status, which it gets at its first computation
/// (docs/project-persistence.md, #677).
#[test]
fn a_run_just_created_is_queued_and_its_branch_has_no_status() {
    let dir = TempDir::new("server-queued-branch");
    let files = ProjectFiles::new(&dir.path().join("store"), None).unwrap();
    let tick = crate::support::data("tick_core.json");
    files.create_project("p").unwrap();
    let scenario = b"{\"duration_minutes\":60,\"id\":\"s\",\"seed\":1}".to_vec();
    files.save_scenario("p", &scenario, &sha256_hex(&scenario)).unwrap();
    let engine = engine();
    let run = NewRun {
        run_id: "r",
        scenario_id: "s",
        scenario_version: 1,
        seed: 1.into(),
        model_versions: &engine,
        evidence: br#"{"schema_version":1}"#,
        created_at: "2026-11-15T01:30:00Z",
    };
    files.create_run("p", &run).unwrap();
    let lease = files.claim_branch("p", "r", "main").unwrap();
    let start = sheltersim_store::stored::FromStart { export: &tick, world: Some("small_replay"), ticks: 0, save_every: 360 };
    files.start_branch(&lease, "p", "r", "main", &start).unwrap();
    lease.release();

    let (run, branches) = files.run_listing("p", "r").unwrap();
    let answer = sheltersim_core::answers::records::run_answer("p", "r", &sheltersim_core::answers::records::RunFiles { run, branches }, None).unwrap();
    let answer: Value = serde_json::from_slice(&answer).unwrap();
    assert_eq!(answer["status"], "queued");
    assert_eq!(answer["branches"][0]["branch_id"], "main");
    assert_eq!(answer["branches"][0]["computed_until"], 0);
    assert!(answer["branches"][0].get("status").is_none(), "{}", answer["branches"][0]);
}
