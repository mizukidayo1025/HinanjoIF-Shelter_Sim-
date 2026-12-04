//! The computing procedure of a stored Run without I/O (`compute`, #476): a host in memory does its
//! steps as the browser's `js/procedure.mjs` and the store's `sheltersim_store::compute` do them
//! with their files. Computed from the start and gone on with in chunks, it writes the browser's
//! stored Runs (`tests/data/stored_runs/`, with the fixtures' stand-in compression) byte for byte;
//! the branch's record moves at each saved point and at the target; a line cut short after the
//! head is cut off first; a computation stopped early saves where it got to; a fork, a question's
//! turn and the recovery of an interrupted branch take their steps; and what is refused is
//! refused with the store's texts, a target outside what is left before anything is cut.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;

use serde_json::Value;
use sheltersim_core::answers::Failure;
use sheltersim_core::checkpoint::sha256_hex;
use sheltersim_core::compute::{BranchRecord, ForkRequest, Given, Lineage, Procedure, Start, Step, Where, OUT_OF_RANGE};
use sheltersim_core::model_version;
use sheltersim_core::run_store::Journal;

fn data(path: &str) -> Vec<u8> {
    fs::read(format!("{}/tests/data/{path}", env!("CARGO_MANIFEST_DIR"))).unwrap()
}

fn fixture(name: &str) -> Vec<u8> {
    data(&format!("stored_runs/{name}.journal.jsonl"))
}

fn summary(name: &str) -> Value {
    let runs: Value = serde_json::from_slice(&data("stored_runs/runs.json")).unwrap();
    runs[name].clone()
}

/// What `node_stored_runs.mjs` compresses the fixtures' pieces with: deflate's stored blocks.
fn stored_deflate(raw: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(raw.len() + 5);
    let chunks: Vec<&[u8]> = if raw.is_empty() { vec![raw] } else { raw.chunks(65535).collect() };
    for (index, chunk) in chunks.iter().enumerate() {
        let length = chunk.len() as u16;
        out.push(u8::from(index + 1 == chunks.len()));
        out.extend_from_slice(&length.to_le_bytes());
        out.extend_from_slice(&(!length).to_le_bytes());
        out.extend_from_slice(chunk);
    }
    out
}

fn key(at: &Where, name: &str) -> String {
    format!("{}/{}/{}/{name}", at.project, at.run, at.branch)
}

/// A store in memory: each branch's journal and data.pack (with each piece's bytes before
/// compression by where it starts), the records by path, the locks held by others and taken, the
/// records written and the steps done.
#[derive(Default)]
struct Memory {
    files: BTreeMap<String, Vec<u8>>,
    raw: BTreeMap<(String, u64), Vec<u8>>,
    records: BTreeMap<String, Vec<u8>>,
    held: BTreeSet<String>,
    taken: BTreeSet<String>,
    written: Vec<BranchRecord>,
    steps: Vec<Step>,
}

impl Memory {
    /// A Run `p/r` whose record holds the engine's versions.
    fn new() -> Self {
        let mut memory = Self::default();
        let versions = serde_json::to_value(model_version::engine_signatures()).unwrap();
        memory.records.insert("p/r/run.json".to_owned(), serde_json::to_vec(&serde_json::json!({"model_versions": versions, "status": "queued"})).unwrap());
        memory
    }

    fn record(&self, at: &Where) -> Option<Value> {
        self.records.get(&key(at, "branch.json")).map(|bytes| serde_json::from_slice(bytes).unwrap())
    }

    fn set_status(&mut self, path: String, status: &str) {
        let mut record: Value = serde_json::from_slice(&self.records[&path]).unwrap();
        record["status"] = status.into();
        self.records.insert(path, serde_json::to_vec(&record).unwrap());
    }

    /// Does the procedure's steps up to `Compute` or `Done`, or to its failure.
    fn try_run(&mut self, procedure: &mut Procedure) -> Result<Step, Failure> {
        loop {
            let step = procedure.next()?;
            self.steps.push(step.clone());
            let given = match &step {
                Step::Compute | Step::Done => return Ok(step),
                Step::RunRecord { project, run } => Given::Text(self.records.get(&format!("{project}/{run}/run.json")).cloned()),
                Step::BranchRecord { at, .. } => Given::Text(self.records.get(&key(at, "branch.json")).cloned()),
                Step::Branches { project, run } => {
                    let prefix = format!("{project}/{run}/");
                    Given::Texts(
                        self.records
                            .iter()
                            .filter(|(path, _)| path.starts_with(&prefix) && path.ends_with("/branch.json"))
                            .map(|(_, bytes)| bytes.clone())
                            .collect(),
                    )
                }
                Step::Projects => Given::Ids(vec!["p".to_owned()]),
                Step::Runs { .. } => Given::Ids(vec!["r".to_owned()]),
                Step::Journal(at) => Given::Text(self.files.get(&key(at, "journal.jsonl")).cloned()),
                Step::Piece { at, stored } => Given::Text(Some(self.raw[&(key(at, "data.pack"), stored.offset)].clone())),
                Step::Create(at) => {
                    self.files.insert(key(at, "journal.jsonl"), Vec::new());
                    self.files.insert(key(at, "data.pack"), Vec::new());
                    Given::Nothing
                }
                Step::Truncate { at, journal, data } => {
                    self.files.get_mut(&key(at, "journal.jsonl")).unwrap().truncate(*journal as usize);
                    if let Some(data) = data {
                        self.files.get_mut(&key(at, "data.pack")).unwrap().truncate(*data as usize);
                    }
                    Given::Nothing
                }
                Step::WritePiece { at, .. } => {
                    let raw = procedure.raw().to_vec();
                    let stored = stored_deflate(&raw);
                    let file = self.files.entry(key(at, "data.pack")).or_default();
                    let offset = file.len() as u64;
                    file.extend_from_slice(&stored);
                    self.raw.insert((key(at, "data.pack"), offset), raw);
                    Given::Place { offset, length: stored.len() as u64 }
                }
                Step::AppendLine(at) => {
                    self.files.entry(key(at, "journal.jsonl")).or_default().extend_from_slice(procedure.line());
                    Given::Nothing
                }
                Step::WriteBranch { project, run, record } => {
                    let mut value = record.to_value();
                    if record.status.is_none() {
                        value.as_object_mut().unwrap().remove("status");
                    }
                    self.records.insert(format!("{project}/{run}/{}/branch.json", record.branch_id), serde_json::to_vec(&value).unwrap());
                    self.written.push(record.clone());
                    Given::Nothing
                }
                Step::SetStatus { at, status } => {
                    self.set_status(key(at, "branch.json"), status);
                    self.set_status(format!("{}/{}/run.json", at.project, at.run), status);
                    Given::Nothing
                }
                Step::SetRunStatus { project, run, status } => {
                    self.set_status(format!("{project}/{run}/run.json"), status);
                    Given::Nothing
                }
                Step::TryLock(at) => {
                    let name = key(at, "lock");
                    let free = !self.held.contains(&name);
                    if free {
                        self.taken.insert(name);
                    }
                    Given::Lock(free)
                }
                Step::Unlock(at) => {
                    assert!(self.taken.remove(&key(at, "lock")), "a lock let go that was not taken");
                    Given::Nothing
                }
            };
            procedure.give(given).unwrap();
        }
    }

    fn run(&mut self, procedure: &mut Procedure) -> Step {
        self.try_run(procedure).unwrap_or_else(|failure| panic!("{}", text(failure)))
    }

    /// Goes on with `at` to `target`, `ticks` at a time: its status.
    fn go_on(&mut self, at: &Where, target: i64, ticks: u64) -> &'static str {
        let mut procedure = Procedure::go_on(at.clone(), target);
        while self.run(&mut procedure) == Step::Compute {
            procedure.advance(ticks).unwrap();
        }
        procedure.status().unwrap()
    }

    /// The refusal a procedure ends with.
    fn refusal(&mut self, procedure: &mut Procedure) -> String {
        match self.try_run(procedure) {
            Err(Failure::Refused(refusal)) => refusal.error,
            Err(Failure::Error(error)) => panic!("an error, not a refusal: {error}"),
            Ok(step) => panic!("{step:?}, not refused"),
        }
    }
}

fn text(failure: Failure) -> String {
    match failure {
        Failure::Refused(refusal) => refusal.error,
        Failure::Error(error) => error.to_string(),
    }
}

fn tick_start(save_every: u64) -> Start {
    Start { export: data("tick_core.json"), world: Some("small_replay".to_owned()), save_every }
}

fn duration() -> i64 {
    sheltersim_core::compute::plain_run(&data("tick_core.json"), Some("small_replay")).unwrap().duration().unwrap()
}

#[test]
fn computed_from_the_start_it_writes_the_browsers_stored_runs() {
    for (name, every) in [("from_zero", 360), ("no_points", 0)] {
        let mut memory = Memory::new();
        let at = Where::new("p", "r", "main");
        let mut procedure = Procedure::from_start(at.clone(), tick_start(every), Some(model_version::engine_signatures()), None);
        while memory.run(&mut procedure) == Step::Compute {
            procedure.advance(50).unwrap();
        }
        assert_eq!(procedure.status(), Some("completed"));
        assert!(memory.files[&key(&at, "journal.jsonl")] == fixture(name), "{name}: the journal is not the browser's");
        let pack = &memory.files[&key(&at, "data.pack")];
        assert_eq!(
            (pack.len() as u64, sha256_hex(pack)),
            (summary(name)["data_bytes"].as_u64().unwrap(), summary(name)["data_sha256"].as_str().unwrap().to_owned())
        );
        // Without a lineage, no record is written.
        assert!(memory.written.is_empty(), "{name}");
    }
}

#[test]
fn going_on_in_chunks_moves_the_record_at_each_saved_point_and_writes_the_browsers_run() {
    let mut memory = Memory::new();
    let at = Where::new("p", "r", "main");
    let mut start = Procedure::start(at.clone(), tick_start(360));
    assert_eq!(memory.run(&mut start), Step::Done);
    let record = memory.record(&at).unwrap();
    assert_eq!((record["computed_until"].as_i64(), record.get("status")), (Some(0), None));
    memory.written.clear();

    assert_eq!(memory.go_on(&at, 360 + 140, 60), "paused");
    let moved: Vec<_> = memory.written.iter().map(|record| (record.computed_until, record.status.clone())).collect();
    assert_eq!(moved, [(Some(360), Some("running".to_owned())), (Some(500), Some("running".to_owned()))]);
    memory.written.clear();
    let duration = duration();
    assert_eq!(memory.go_on(&at, duration, 60), "completed");
    let last = memory.written.last().unwrap();
    assert_eq!(last.computed_until, Some(duration));
    // The fixture `computed` is this Run, whose start the browser copied from the sample.
    assert!(memory.files[&key(&at, "journal.jsonl")] == fixture("computed"), "the journal is not the browser's");
    let pack = &memory.files[&key(&at, "data.pack")];
    assert_eq!(sha256_hex(pack), summary("computed")["data_sha256"].as_str().unwrap());
    let journal = Journal::parse(&memory.files[&key(&at, "journal.jsonl")]).unwrap();
    assert_eq!(last.checkpoint_hash.as_deref(), Some(journal.entries().last().unwrap().head.as_str()));
}

#[test]
fn the_ticks_run_alone_and_the_steps_after_them_store_what_they_made() {
    let mut memory = Memory::new();
    let at = Where::new("p", "r", "main");
    memory.run(&mut Procedure::start(at.clone(), tick_start(360)));
    let mut procedure = Procedure::go_on(at.clone(), 120);
    assert_eq!(memory.run(&mut procedure), Step::Compute);
    // Nothing is given at `Compute`: the host runs the ticks or stops.
    assert!(procedure.give(Given::Nothing).is_err());
    let journal = memory.files[&key(&at, "journal.jsonl")].clone();
    assert_eq!(procedure.advance(60).unwrap(), 60);
    // The ticks write nothing: the files are the same until the steps after them are done.
    assert_eq!(memory.files[&key(&at, "journal.jsonl")], journal);
    assert!(procedure.advance(60).is_err(), "ticks again before the steps of the last are done");
    memory.steps.clear();
    assert_eq!(memory.run(&mut procedure), Step::Compute);
    assert!(memory.steps.iter().all(|step| matches!(step, Step::WritePiece { .. } | Step::AppendLine(_) | Step::Compute)), "{:?}", memory.steps);
}

#[test]
fn going_on_cuts_off_what_a_computation_left_after_the_head() {
    let mut memory = Memory::new();
    let at = Where::new("p", "r", "main");
    memory.run(&mut Procedure::start(at.clone(), tick_start(360)));
    let head = (memory.files[&key(&at, "journal.jsonl")].len() as u64, memory.files[&key(&at, "data.pack")].len() as u64);
    // A computation that wrote past the head and stopped before it moved the record: whole lines,
    // then a line cut short.
    let mut procedure = Procedure::go_on(at.clone(), 300);
    memory.run(&mut procedure);
    procedure.advance(60).unwrap();
    memory.run(&mut procedure);
    memory.files.get_mut(&key(&at, "journal.jsonl")).unwrap().extend_from_slice(b"{\"kind\":\"log_block\",\"off");
    assert!(memory.files[&key(&at, "journal.jsonl")].len() as u64 > head.0);
    memory.steps.clear();
    assert_eq!(memory.go_on(&at, 300, 60), "paused");
    let cut = memory.steps.iter().find_map(|step| match step {
        Step::Truncate { journal, data, .. } => Some((*journal, *data)),
        _ => None,
    });
    assert_eq!(cut, Some((head.0, Some(head.1))));
    // From the head, it reaches the target as a computation that was never cut short does.
    let mut clean = Memory::new();
    clean.run(&mut Procedure::start(at.clone(), tick_start(360)));
    assert_eq!(clean.go_on(&at, 300, 60), "paused");
    assert!(memory.files[&key(&at, "journal.jsonl")] == clean.files[&key(&at, "journal.jsonl")]);
}

#[test]
fn a_computation_stopped_early_saves_where_it_got_to() {
    let mut memory = Memory::new();
    let at = Where::new("p", "r", "main");
    memory.run(&mut Procedure::start(at.clone(), tick_start(360)));
    let mut procedure = Procedure::go_on(at.clone(), 1000);
    memory.run(&mut procedure);
    // Stopped at the head: nothing written.
    let mut at_head = Procedure::go_on(at.clone(), 1000);
    memory.run(&mut at_head);
    at_head.stop().unwrap();
    memory.written.clear();
    assert_eq!(memory.run(&mut at_head), Step::Done);
    assert_eq!(at_head.status(), Some("paused"));
    assert!(memory.written.is_empty());
    // Stopped after two chunks: a saved point at minute 120 and the record there.
    let mut procedure = Procedure::go_on(at.clone(), 1000);
    memory.run(&mut procedure);
    for _ in 0..2 {
        procedure.advance(60).unwrap();
        assert_eq!(memory.run(&mut procedure), Step::Compute);
    }
    procedure.stop().unwrap();
    assert_eq!(memory.run(&mut procedure), Step::Done);
    assert_eq!(procedure.status(), Some("paused"));
    let record = memory.written.last().unwrap();
    assert_eq!((record.computed_until, record.status.as_deref()), (Some(120), Some("running")));
    let journal = Journal::parse(&memory.files[&key(&at, "journal.jsonl")]).unwrap();
    assert_eq!(journal.saved(journal.saved_points()[0]).unwrap().minute, 120);
}

#[test]
fn what_is_refused_is_refused_with_the_stores_texts() {
    let mut memory = Memory::new();
    let at = Where::new("p", "r", "main");
    // A branch without a head.
    memory
        .records
        .insert(key(&at, "branch.json"), br#"{"branch_id":"main","parent_branch_id":null,"fork_minute":0,"computed_until":0,"checkpoint_hash":null}"#.to_vec());
    assert_eq!(memory.refusal(&mut Procedure::go_on(at.clone(), 60)), "branch has no computed minutes");
    memory.run(&mut Procedure::start(at.clone(), tick_start(360)));
    // A target outside what is left.
    assert_eq!(memory.refusal(&mut Procedure::go_on(at.clone(), duration() + 1)), OUT_OF_RANGE);
    assert_eq!(memory.refusal(&mut Procedure::go_on(at.clone(), 0)), OUT_OF_RANGE);
    // A child that is there, and a parent whose state is not the one the preview saw.
    let request = |child: &str, state_hash: Option<&str>| ForkRequest {
        parent: "main".to_owned(),
        child: child.to_owned(),
        minute: 0,
        program: "{}".to_owned(),
        approved_program_hash: "x".to_owned(),
        state_hash: state_hash.map(str::to_owned),
    };
    assert_eq!(memory.refusal(&mut Procedure::fork("p", "r", request("main", None))), "child branch already exists");
    assert_eq!(memory.refusal(&mut Procedure::fork("p", "r", request("c1", Some("not the state")))), "source state changed; preview the intervention again");
}

#[test]
fn a_computation_from_the_start_with_its_record_marks_it_running_then_completed_or_failed() {
    let mut memory = Memory::new();
    let at = Where::new("p", "r", "main");
    let lineage = Lineage::default();
    let mut procedure = Procedure::from_start(at.clone(), tick_start(360), None, Some(lineage.clone()));
    while memory.run(&mut procedure) == Step::Compute {
        procedure.advance(720).unwrap();
    }
    let statuses: Vec<_> = memory.written.iter().map(|record| record.status.clone().unwrap()).collect();
    assert_eq!(statuses, ["running", "completed"]);
    assert_eq!(memory.steps[0].name(), "run_record");
    // A start that is not a world: the record is marked failed.
    memory.written.clear();
    let mut failing = Procedure::from_start(at.clone(), Start { export: b"{}".to_vec(), world: None, save_every: 360 }, None, Some(lineage));
    assert!(memory.try_run(&mut failing).is_err());
    assert!(failing.fail());
    assert_eq!(memory.run(&mut failing), Step::Done);
    let statuses: Vec<_> = memory.written.iter().map(|record| (record.status.clone().unwrap(), record.checkpoint_hash.clone())).collect();
    assert_eq!(statuses, [("running".to_owned(), None), ("failed".to_owned(), None)]);
    assert_eq!(failing.status(), Some("failed"));
}

#[test]
fn a_turn_is_kept_after_the_end_line_a_line_cut_short_cut_off_first() {
    let mut memory = Memory::new();
    let at = Where::new("p", "r", "main");
    let mut procedure = Procedure::from_start(at.clone(), tick_start(360), None, Some(Lineage::default()));
    while memory.run(&mut procedure) == Step::Compute {
        procedure.advance(720).unwrap();
    }
    let end = memory.files[&key(&at, "journal.jsonl")].len();
    memory.files.get_mut(&key(&at, "journal.jsonl")).unwrap().extend_from_slice(b"{\"kind\":");
    assert_eq!(memory.run(&mut Procedure::keep_turn(at.clone(), br#"{"question":"q"}"#.to_vec())), Step::Done);
    let journal = Journal::parse(&memory.files[&key(&at, "journal.jsonl")]).unwrap();
    assert!(!journal.torn());
    assert_eq!(journal.entries().len(), Journal::parse(&memory.files[&key(&at, "journal.jsonl")][..end]).unwrap().entries().len() + 1);
    assert_eq!(journal.turns().len(), 1);
    // A Run not computed to its end keeps no turn.
    let other = Where::new("p", "r", "b");
    memory.run(&mut Procedure::start(other.clone(), tick_start(360)));
    let refused = memory.try_run(&mut Procedure::keep_turn(other, b"{}".to_vec()));
    assert!(matches!(refused, Err(Failure::Error(_))), "{refused:?}");
}

#[test]
fn a_going_on_refused_for_its_target_cuts_nothing_off() {
    // #624: the target is checked before the cut, so a refusal leaves the files as they are.
    let mut memory = Memory::new();
    let at = Where::new("p", "r", "main");
    memory.run(&mut Procedure::start(at.clone(), tick_start(360)));
    let files = |memory: &Memory| (memory.files[&key(&at, "journal.jsonl")].clone(), memory.files[&key(&at, "data.pack")].clone());
    let duration = duration();
    // A line cut short after the head: a target not after the head, or past the end, keeps it.
    memory.files.get_mut(&key(&at, "journal.jsonl")).unwrap().extend_from_slice(b"{\"kind\":");
    let before = files(&memory);
    memory.steps.clear();
    for target in [0, duration + 1] {
        assert_eq!(memory.refusal(&mut Procedure::go_on(at.clone(), target)), OUT_OF_RANGE);
    }
    assert!(!memory.steps.iter().any(|step| matches!(step, Step::Truncate { .. })), "{:?}", memory.steps);
    assert!(files(&memory) == before, "a going on refused changed the files");
    // A branch computed to its end, with a question's turn after its "end" line: nothing is left
    // to compute, so every target is refused, and the turn stays.
    assert_eq!(memory.go_on(&at, duration, 720), "completed");
    assert_eq!(memory.run(&mut Procedure::keep_turn(at.clone(), br#"{"question":"q"}"#.to_vec())), Step::Done);
    let before = files(&memory);
    assert_eq!(Journal::parse(&before.0).unwrap().turns().len(), 1);
    memory.steps.clear();
    for target in [1, duration, duration + 1] {
        assert_eq!(memory.refusal(&mut Procedure::go_on(at.clone(), target)), OUT_OF_RANGE);
    }
    assert!(!memory.steps.iter().any(|step| matches!(step, Step::Truncate { .. })), "{:?}", memory.steps);
    assert!(files(&memory) == before, "a going on refused changed the files");
    assert_eq!(Journal::parse(&memory.files[&key(&at, "journal.jsonl")]).unwrap().turns().len(), 1);
}

#[test]
fn a_branch_left_running_with_its_lock_free_is_interrupted() {
    let mut memory = Memory::new();
    for (branch, status) in [("a", "running"), ("b", "running"), ("c", "paused")] {
        let record =
            format!(r#"{{"branch_id":"{branch}","parent_branch_id":null,"fork_minute":0,"computed_until":0,"checkpoint_hash":null,"status":"{status}"}}"#);
        memory.records.insert(format!("p/r/{branch}/branch.json"), record.into_bytes());
    }
    // Another writer holds b.
    memory.held.insert("p/r/b/lock".to_owned());
    let mut procedure = Procedure::recover();
    assert_eq!(memory.run(&mut procedure), Step::Done);
    assert_eq!(procedure.recovered(), [Where::new("p", "r", "a")]);
    let status = |branch: &str| memory.record(&Where::new("p", "r", branch)).unwrap()["status"].as_str().unwrap().to_owned();
    assert_eq!((status("a"), status("b"), status("c")), ("interrupted".to_owned(), "running".to_owned(), "paused".to_owned()));
    let run: Value = serde_json::from_slice(&memory.records["p/r/run.json"]).unwrap();
    assert_eq!(run["status"], "interrupted");
    assert!(memory.taken.is_empty(), "a lock was kept");
    // The Run's record is written before the branch's: a host stopped between the two leaves the
    // branch running, which the next recovery finds, not its Run running alone (#650).
    let writes: Vec<&str> = memory.steps.iter().map(Step::name).filter(|name| matches!(*name, "set_run_status" | "write_branch")).collect();
    assert_eq!(writes, ["set_run_status", "write_branch"]);
}

#[test]
fn a_branch_left_running_at_its_run_s_end_is_completed() {
    // A computation stores its last minute and moves the record there, still `running`; its host
    // sets the final status after it (the server after the report's review). A host that ended in
    // between left a branch nothing could complete: `interrupted`, with no minute left to resume.
    let status = |memory: &Memory, path: &str| serde_json::from_slice::<Value>(&memory.records[path]).unwrap()["status"].as_str().unwrap().to_owned();
    let duration = duration();
    let (ended, stopped) = (Where::new("p", "r", "ended"), Where::new("p", "r", "stopped"));
    let mut memory = Memory::new();
    memory.run(&mut Procedure::start(ended.clone(), tick_start(360)));
    assert_eq!(memory.go_on(&ended, duration, 720), "completed");
    let record = memory.record(&ended).unwrap();
    assert_eq!((record["status"].as_str(), record["computed_until"].as_i64()), (Some("running"), Some(duration)));
    let mut procedure = Procedure::recover();
    assert_eq!(memory.run(&mut procedure), Step::Done);
    assert_eq!(procedure.recovered(), [ended.clone()]);
    assert_eq!((status(&memory, "p/r/ended/branch.json"), status(&memory, "p/r/run.json")), ("completed".to_owned(), "completed".to_owned()));
    assert_eq!(memory.record(&ended).unwrap()["checkpoint_hash"], record["checkpoint_hash"]);
    // A branch left before its Run's end is interrupted as before, and so is its Run; one whose
    // journal cannot be read is too.
    memory.run(&mut Procedure::start(stopped.clone(), tick_start(360)));
    assert_eq!(memory.go_on(&stopped, 360, 720), "paused");
    memory.set_status(key(&ended, "branch.json"), "running");
    memory.files.insert(key(&ended, "journal.jsonl"), b"not a journal\n".to_vec());
    let mut procedure = Procedure::recover();
    assert_eq!(memory.run(&mut procedure), Step::Done);
    assert_eq!(procedure.recovered(), [ended, stopped]);
    for path in ["p/r/ended/branch.json", "p/r/stopped/branch.json", "p/r/run.json"] {
        assert_eq!(status(&memory, path), "interrupted", "{path}");
    }
    assert!(memory.taken.is_empty(), "a lock was kept");
}

#[test]
fn a_step_is_json_a_host_in_another_language_reads() {
    let at = Where::new("p", "r", "main");
    let piece = Step::Truncate { at: at.clone(), journal: 10, data: None };
    assert_eq!(piece.to_json(), r#"{"branch":"main","data":null,"do":"truncate","journal":10,"project":"p","run":"r"}"#);
    let record = BranchRecord { branch_id: "main".to_owned(), computed_until: Some(360), status: Some("running".to_owned()), ..BranchRecord::default() };
    let write = Step::WriteBranch { project: "p".to_owned(), run: "r".to_owned(), record };
    let value: Value = serde_json::from_str(&write.to_json()).unwrap();
    assert_eq!(value["record"]["computed_until"], 360);
    assert_eq!(value["record"]["parent_branch_id"], Value::Null);
    assert_eq!(Step::Compute.to_json(), r#"{"do":"compute"}"#);
}

/// Everyone eligible, no cap and no cooldown: the limits the linked Runs here are computed within.
const OPEN_LIMITS: &[u8] =
    br#"{"social":{"stress_threshold":0.0,"cooldown_minutes":0,"global_per_day":1000,"per_agent_per_day":1000},"priority":{"stress_threshold":0.0,"global_per_day":1000}}"#;

/// Answers each task with the first choice it allows (a priority of 1), as `llm_link.rs`'s fake.
struct FirstChoice;

impl sheltersim_core::llm::LlmLink for FirstChoice {
    fn complete(&mut self, task: &sheltersim_core::llm::Task) -> sheltersim_core::error::Result<sheltersim_core::llm::Reply> {
        use sheltersim_core::llm;
        let input: Value = serde_json::from_str(&task.input_text).unwrap();
        let text = match task.task {
            llm::SUPPORT_PRIORITY => r#"{"priority":1,"rationale":"r"}"#.to_owned(),
            llm::SOCIAL_SUPPORT_REQUEST => r#"{"action":"offer_reassurance"}"#.to_owned(),
            _ => {
                serde_json::json!({"event_id": input["event_id"], "action": input["allowed_choices"][0], "reason_short": input["reason_codes"][0]}).to_string()
            }
        };
        Ok(llm::Reply {
            text,
            outcome: "recorded".to_owned(),
            fallback_used: false,
            cache_hit: false,
            model_id: Some("claude-haiku-test".to_owned()),
            estimated_cost_usd: 0.0,
            api_request_count: 1,
            input_tokens: 1,
            output_tokens: 1,
        })
    }
}

/// An EffectProgram that adds one staff member to the zone `zone` at `minute`, as approved (its
/// JSON text).
fn staff_program(minute: i64, zone: &str) -> String {
    serde_json::json!({
        "compiler_provenance": {"compiler_kind": "offline_rule", "compiler_version": "h06-offline-v1"},
        "effects": [{
            "effect_id": "effect-1-add_staff",
            "op": "add_staff",
            "parameters": {"count": 1},
            "policy_dependencies": ["staff_operations"],
            "source_id": "test",
            "start_minute": minute,
            "target_selector": {"kind": "zone", "target_id": zone},
            "units": "staff_member"
        }],
        "narrative": "test",
        "program_id": "fork-test",
        "simulation_start_minute": minute,
        "source_text": "add one staff",
        "support_mode": "native"
    })
    .to_string()
}

/// A fork of a Run computed with a link within limits that are not the model's defaults, made
/// between two saved points: the parent's Run at the fork's minute is the one the Run reached
/// there, and the child gone on with the same link and limits is the Run that applied the program
/// at that minute without stopping (#629). The host gives the fork nothing: the parent's stored Run
/// says how it was linked.
#[test]
fn a_fork_between_saved_points_of_a_run_with_its_own_llm_limits_is_the_runs_world() {
    use sheltersim_core::llm::Limits;
    use sheltersim_core::plain::PlainRun;
    let limits = Limits::from_json(OPEN_LIMITS).unwrap();
    let export = data("tick_core.json");
    let start = Start { export: export.clone(), world: Some("generated".to_owned()), save_every: 300 };
    let mut memory = Memory::new();
    let at = Where::new("p", "r", "main");
    assert_eq!(memory.run(&mut Procedure::start(at.clone(), start)), Step::Done);
    let duration = sheltersim_core::compute::plain_run(&export, Some("generated")).unwrap().duration().unwrap();
    // The parent computed to its end with the link, within the open limits.
    let mut going = Procedure::go_on(at.clone(), duration);
    let mut linked = false;
    while memory.run(&mut going) == Step::Compute {
        if !linked {
            going.run_mut().unwrap().set_llm(Box::new(FirstChoice), limits).unwrap();
            linked = true;
        }
        going.advance(60).unwrap();
    }
    assert_eq!(going.status(), Some("completed"));
    let journal = Journal::parse(&memory.files[&key(&at, "journal.jsonl")]).unwrap();
    assert!(journal.end().unwrap().counts.tape > 0);
    let points: Vec<i64> = journal.saved_points().iter().map(|index| journal.saved(*index).unwrap().minute).collect();
    assert_eq!(points, [300, duration]);

    // The Run that did not stop: the same link and limits, the program applied at the minute. The
    // state there with the program applied, and at the end.
    let straight = |minute: i64| {
        let mut run = PlainRun::of_worlds_json(&export, "generated").unwrap();
        run.set_llm(Box::new(FirstChoice), limits).unwrap();
        assert_eq!(run.advance(minute as u64).unwrap(), minute as u64);
        run.apply_effect_program_json(staff_program(minute, "staff").as_bytes()).unwrap();
        let at_minute = run.state_digest().unwrap();
        let left = (duration - minute) as u64;
        assert_eq!(run.advance(left).unwrap(), left);
        (at_minute, run.state_digest().unwrap())
    };
    // The fork at the minute (the child's state hash there), then the child gone on with the same
    // link and limits to the end.
    let mut forked = |child: &str, minute: i64| {
        let request = ForkRequest {
            parent: "main".to_owned(),
            child: child.to_owned(),
            minute,
            program: staff_program(minute, "staff"),
            approved_program_hash: "x".to_owned(),
            state_hash: None,
        };
        let mut fork = Procedure::fork("p", "r", request);
        assert_eq!(memory.run(&mut fork), Step::Done);
        let at_minute = fork.state_hash().to_owned();
        let mut going = Procedure::go_on(Where::new("p", "r", child), duration);
        let mut linked = false;
        while memory.run(&mut going) == Step::Compute {
            if !linked {
                going.run_mut().unwrap().set_llm(Box::new(FirstChoice), limits).unwrap();
                linked = true;
            }
            going.advance(60).unwrap();
        }
        assert_eq!(going.status(), Some("completed"));
        (at_minute, going.run().unwrap().state_digest().unwrap())
    };
    // At a saved point, the fork is the Run that did not stop.
    assert_eq!(forked("c300", 300), straight(300));
    // Between two saved points, it is the same Run too.
    let (fork_at, fork_end) = forked("c301", 301);
    let (straight_at, straight_end) = straight(301);
    assert_eq!(fork_at, straight_at, "the child at the fork's minute is not the Run that applied the program there");
    assert_eq!(fork_end, straight_end, "the child at the end is not the Run that applied the program at the minute");
}

/// The "llm_link" lines of a branch's journal: each one's index and link.
fn link_lines(memory: &Memory, at: &Where) -> Vec<(usize, Option<sheltersim_core::llm::Linked>)> {
    let journal = Journal::parse(&memory.files[&key(at, "journal.jsonl")]).unwrap();
    let lines = journal.entries().iter().enumerate();
    lines
        .filter_map(|(index, entry)| match entry.line {
            sheltersim_core::run_store::Line::Link(link) => Some((index, link)),
            _ => None,
        })
        .collect()
}

/// A branch's stored Run says how it is linked once, before the first pieces computed with the
/// link, however often it is gone on with (#628, #629). A fork's says it again, as the seek linked
/// the parent's Run, so the child is sought without its parent's lines. Gone on with without a link,
/// the Run is still linked as it was, to its tape: a call past the tape's end stops the
/// computation instead of computing another world.
#[test]
fn a_stored_run_says_once_how_it_is_linked_and_a_forks_says_it_again() {
    use sheltersim_core::llm::{Limits, Linked, REPLAY_MISSING};
    let limits = Limits::from_json(OPEN_LIMITS).unwrap();
    let linked = Some(Linked { offline: false, limits });
    let export = data("tick_core.json");
    let start = Start { export: export.clone(), world: Some("generated".to_owned()), save_every: 120 };
    let mut memory = Memory::new();
    let at = Where::new("p", "r", "main");
    assert_eq!(memory.run(&mut Procedure::start(at.clone(), start)), Step::Done);
    let duration = sheltersim_core::compute::plain_run(&export, Some("generated")).unwrap().duration().unwrap();
    // Goes on to `target` 50 ticks at a time, the Run given the link before its first tick.
    let go_on_linked = |memory: &mut Memory, at: &Where, target: i64| {
        let mut going = Procedure::go_on(at.clone(), target);
        let mut given = false;
        while memory.run(&mut going) == Step::Compute {
            if !given {
                going.run_mut().unwrap().set_llm(Box::new(FirstChoice), limits).unwrap();
                given = true;
            }
            going.advance(50).unwrap();
        }
        going.status().unwrap()
    };
    assert!(link_lines(&memory, &at).is_empty());
    assert_eq!(go_on_linked(&mut memory, &at, 200), "paused");
    // After the "run" and "export" lines, before the first pieces of the ticks.
    assert_eq!(link_lines(&memory, &at), [(2, linked)]);
    assert_eq!(go_on_linked(&mut memory, &at, duration), "completed");
    assert_eq!(link_lines(&memory, &at), [(2, linked)]);
    let journal = Journal::parse(&memory.files[&key(&at, "journal.jsonl")]).unwrap();
    assert!(journal.end().unwrap().counts.tape > 0);

    // A fork between two saved points: the child's stored Run says how it is linked after its
    // "run" and "fork" lines, before its first saved point.
    let request = ForkRequest {
        parent: "main".to_owned(),
        child: "child".to_owned(),
        minute: 250,
        program: staff_program(250, "staff"),
        approved_program_hash: "x".to_owned(),
        state_hash: None,
    };
    assert_eq!(memory.run(&mut Procedure::fork("p", "r", request)), Step::Done);
    let child = Where::new("p", "r", "child");
    assert_eq!(link_lines(&memory, &child), [(2, linked)]);
    // Gone on with without a link: linked as it was, with nothing left on the tape to answer from.
    let mut going = Procedure::go_on(child.clone(), duration);
    assert_eq!(memory.run(&mut going), Step::Compute);
    assert_eq!(going.run().unwrap().linked(), linked);
    let stopped = loop {
        match going.advance(50) {
            Ok(_) => assert_eq!(memory.run(&mut going), Step::Compute, "the child reached its end without a call"),
            Err(failure) => break text(failure),
        }
    };
    assert!(stopped.contains(REPLAY_MISSING), "{stopped}");
    // Given its link again, it goes on to the end, and says nothing more of it.
    assert_eq!(go_on_linked(&mut memory, &child, duration), "completed");
    assert_eq!(link_lines(&memory, &child), [(2, linked)]);
}

/// A stored Run of format v6 is gone on with as it is (`computed_v6`: the fixture `computed` as the
/// code before format v7 wrote it, #628): going on from its head writes the lines that code wrote,
/// byte for byte, and no other, so the Run stays of format v6. A fork made of it is a Run of this
/// code's format, which reads its parent's pieces.
#[test]
fn a_run_of_format_v6_is_gone_on_with_as_it_is() {
    use sheltersim_core::run_store::{FORMAT, FORMAT_V6};
    let v6 = fixture("computed_v6");
    let mut memory = Memory::new();
    let at = Where::new("p", "r", "main");
    memory.run(&mut Procedure::start(at.clone(), tick_start(360)));
    assert_eq!(memory.go_on(&at, 360 + 140, 60), "paused");
    // The same Run as the code before wrote it up to here: the same lines but the first (the "run"
    // line, of format v6), their pieces at the same places.
    let first = |bytes: &[u8]| bytes.iter().position(|byte| *byte == b'\n').unwrap() + 1;
    let ours = memory.files[&key(&at, "journal.jsonl")].clone();
    let rest = &ours[first(&ours)..];
    assert!(v6[first(&v6)..].starts_with(rest) && ours[..first(&ours)] != v6[..first(&v6)]);
    memory.files.insert(key(&at, "journal.jsonl"), [&v6[..first(&v6)], rest].concat());
    assert_eq!(memory.go_on(&at, duration(), 60), "completed");
    assert!(memory.files[&key(&at, "journal.jsonl")] == v6, "the journal is not the one the code before format v7 wrote");
    assert_eq!(sha256_hex(&memory.files[&key(&at, "data.pack")]), summary("computed")["data_sha256"].as_str().unwrap());
    assert_eq!(Journal::parse(&v6).unwrap().run().unwrap().format, FORMAT_V6);
    // A fork of it at a minute between its saved points, gone on with to the end.
    let request = ForkRequest {
        parent: "main".to_owned(),
        child: "child".to_owned(),
        minute: 400,
        program: staff_program(400, "information_desk"),
        approved_program_hash: "x".to_owned(),
        state_hash: None,
    };
    assert_eq!(memory.run(&mut Procedure::fork("p", "r", request)), Step::Done);
    let child = Where::new("p", "r", "child");
    assert_eq!(memory.go_on(&child, duration(), 60), "completed");
    let journal = Journal::parse(&memory.files[&key(&child, "journal.jsonl")]).unwrap();
    assert_eq!((journal.run().unwrap().format, journal.fork().unwrap().base.minute), (FORMAT, 360));
    assert!(memory.files[&key(&at, "journal.jsonl")] == v6, "the fork changed its parent's journal");
}
