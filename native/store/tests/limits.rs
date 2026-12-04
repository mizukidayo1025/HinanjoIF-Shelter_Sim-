//! The store's limit (the server's `--project-storage-gb`, Issue #426): checked before each write,
//! with Python's text; a computation stopped by it leaves the lines it wrote whole and its record at
//! its last head.

use sheltersim_store::quota::{usage, Quota, CAPACITY_EXCEEDED};
use sheltersim_store::records::{NewRun, ProjectFiles};
use sheltersim_store::stored::{FromStart, StoredRun, StoredRunWriter, DATA, JOURNAL};

use crate::support::{data, engine, journal_of, store_with_run, TempDir};

#[test]
fn a_quota_counts_writes_on_what_it_measured() {
    let dir = TempDir::new("quota");
    std::fs::create_dir_all(dir.path().join("a/b")).unwrap();
    std::fs::write(dir.path().join("a/b/one"), [0u8; 10]).unwrap();
    std::fs::write(dir.path().join("two"), [0u8; 5]).unwrap();
    assert_eq!(usage(dir.path()).unwrap(), sheltersim_store::quota::Usage { bytes: 15, files: 2 });
    let mut quota = Quota::measure(dir.path(), Some(20)).unwrap();
    quota.reserve(5).unwrap();
    assert_eq!(quota.reserve(1).unwrap_err().to_string(), CAPACITY_EXCEEDED);
    quota.release(3);
    quota.reserve(3).unwrap();
    assert_eq!(Quota::measure(dir.path(), None).unwrap(), Quota::unlimited());
}

#[test]
fn a_computation_past_the_limit_stops_with_its_lines_whole() {
    let dir = TempDir::new("limits");
    let open = ProjectFiles::new(dir.path(), None).unwrap();
    open.create_project("p").unwrap();
    let scenario = br#"{"duration_minutes":1440,"id":"s","seed":1}"#;
    open.save_scenario("p", scenario, &sheltersim_core::checkpoint::sha256_hex(scenario)).unwrap();
    let engine = engine();
    open.create_run(
        "p",
        &NewRun {
            run_id: "r",
            scenario_id: "s",
            scenario_version: 1,
            seed: 1.into(),
            model_versions: &engine,
            evidence: br#"{"schema_version":1}"#,
            created_at: "2026-11-15T01:30:00Z",
        },
    )
    .unwrap();
    // Room for half the stored Run.
    let whole = TempDir::new("limits-whole");
    let unlimited = ProjectFiles::new(whole.path(), None).unwrap();
    let tick = data("tick_core.json");
    let start = FromStart { export: &tick, world: Some("small_replay"), ticks: 60, save_every: 360 };
    sheltersim_store::stored::run_and_store(
        whole.path(),
        &start,
        sheltersim_core::model_version::engine_signatures(),
        unlimited.quota().unwrap(),
        unlimited.compress(),
    )
    .unwrap();
    let limit = usage(dir.path()).unwrap().bytes + usage(whole.path()).unwrap().bytes / 2;
    let files = ProjectFiles::new(dir.path(), Some(limit)).unwrap();
    let lease = files.claim_branch("p", "r", "main").unwrap();
    let error = files.compute_branch(&lease, "p", "r", "main", &start).unwrap_err();
    assert_eq!(error.to_string(), CAPACITY_EXCEEDED);
    assert!(usage(dir.path()).unwrap().bytes <= limit);
    let record = files.branch_record("p", "r", "main").unwrap();
    assert_eq!(record["status"], "failed");
    let folder = files.branch_folder("p", "r", "main").unwrap();
    let journal = journal_of(&folder);
    assert!(!journal.torn() && journal.entries().len() > 2);
    assert!(StoredRun::open(&folder, &|_| unreachable!()).unwrap().verify().unwrap().mismatches.is_empty());
    // A record past the limit is refused too.
    let big = vec![b' '; 50_000];
    let mut text = br#"{"duration_minutes":1440,"id":"t","seed":1}"#.to_vec();
    text.extend_from_slice(&big);
    assert_eq!(files.save_scenario("p", &text, &sheltersim_core::checkpoint::sha256_hex(&text)).unwrap_err().to_string(), CAPACITY_EXCEEDED);
}

/// Goes on with `main` of `p`'s `r` to `target`, 60 ticks a chunk: the computation's status.
fn go_on_to(files: &ProjectFiles, target: i64) -> sheltersim_store::Result<&'static str> {
    let lease = files.claim_branch("p", "r", "main").unwrap();
    let mut computation = files.go_on(&lease, "p", "r", "main", target)?;
    let status = loop {
        if let Some(status) = computation.chunk(files, 60)? {
            break status;
        }
    };
    computation.end(files, status)?;
    lease.release();
    Ok(status)
}

/// Going on from a head with an interrupted computation's lines and pieces after it: the bytes cut
/// back no longer count against the limit, so a store whose limit holds the computation's result
/// computes it (#648).
#[test]
fn going_on_counts_the_bytes_cut_back_off_what_the_store_holds() {
    let tick = data("tick_core.json");
    // No saved points: the head moves only at the target.
    let start = FromStart { export: &tick, world: Some("small_replay"), ticks: 60, save_every: 0 };
    let target = sheltersim_store::compute::plain_run(&tick, Some("small_replay")).unwrap().duration().unwrap();
    let started = |root: &std::path::Path| {
        let files = store_with_run(root, None);
        let lease = files.claim_branch("p", "r", "main").unwrap();
        files.start_branch(&lease, "p", "r", "main", &start).unwrap();
        lease.release();
        files
    };
    // What the store holds once the branch is computed to its end.
    let twin = TempDir::new("limits-go-on-twin");
    assert_eq!(go_on_to(&started(twin.path()), target).unwrap(), "completed");
    let result = usage(twin.path()).unwrap().bytes;

    // The branch at minute 0, computed toward its end with room for half of what that writes:
    // stopped by the limit, its head still at minute 0, the lines and pieces it wrote after it.
    let dir = TempDir::new("limits-go-on");
    started(dir.path());
    let at_head = usage(dir.path()).unwrap().bytes;
    let half = ProjectFiles::new(dir.path(), Some(at_head + (result - at_head) / 2)).unwrap();
    assert_eq!(go_on_to(&half, target).unwrap_err().to_string(), CAPACITY_EXCEEDED);
    assert_eq!(half.branch_record("p", "r", "main").unwrap()["computed_until"], 0);
    assert!(usage(dir.path()).unwrap().bytes > at_head);

    // Room for the result, not for the result and what is cut back.
    let limited = ProjectFiles::new(dir.path(), Some(result)).unwrap();
    assert_eq!(go_on_to(&limited, target).map_err(|error| error.to_string()), Ok("completed"));
    assert_eq!(usage(dir.path()).unwrap().bytes, result);
}

/// Computing a branch from the start again empties its two files: what they held no longer counts
/// against the limit (#648).
#[test]
fn computing_a_branch_again_counts_the_files_emptied_off_what_the_store_holds() {
    let tick = data("tick_core.json");
    let start = FromStart { export: &tick, world: Some("small_replay"), ticks: 60, save_every: 360 };
    let dir = TempDir::new("limits-again");
    let files = store_with_run(dir.path(), None);
    let lease = files.claim_branch("p", "r", "main").unwrap();
    files.compute_branch(&lease, "p", "r", "main", &start).unwrap();
    lease.release();
    let once = usage(dir.path()).unwrap().bytes;
    // Room for the same files again, not for them twice.
    let limited = ProjectFiles::new(dir.path(), Some(once)).unwrap();
    let lease = limited.claim_branch("p", "r", "main").unwrap();
    assert_eq!(limited.compute_branch(&lease, "p", "r", "main", &start).map(drop).map_err(|error| error.to_string()), Ok(()));
    assert_eq!(usage(dir.path()).unwrap().bytes, once);

    // The writer of a new stored Run in a folder that holds one counts the same.
    let folder = TempDir::new("limits-writer");
    std::fs::write(folder.path().join(DATA), [0u8; 10]).unwrap();
    std::fs::write(folder.path().join(JOURNAL), [0u8; 5]).unwrap();
    std::fs::write(folder.path().join("other"), [0u8; 3]).unwrap();
    let writer = StoredRunWriter::create(folder.path(), Quota::measure(folder.path(), Some(100)).unwrap()).unwrap();
    assert_eq!(writer.quota(), Quota { limit: Some(100), used: 3 });
}
