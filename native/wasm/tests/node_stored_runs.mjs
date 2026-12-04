// The bytes a Run in the browser stores do not change (Issue #368): small Runs stored with each of
// the browser's ways of writing, compared with the journals and data.pack the committed fixtures
// hold, and the fixtures of the core's tests of the stored Run (native/core/tests/stored_runs.rs).
//
// Usage: node native/wasm/tests/node_stored_runs.mjs PKG_DIR [--write]
//   PKG_DIR: the output of `wasm-bindgen --target nodejs` for sheltersim_wasm.wasm.
//   --write: write the fixtures again instead of comparing (after a change that is meant to move
//            them: a world of the fixtures, the model, or the format).
//
// Compressing is the host's (js/run_store.mjs: CompressionStream("deflate-raw")), and its bytes may
// differ between zlib's versions, so here a stand-in writes each piece as deflate's stored blocks:
// deflate-raw any DecompressionStream reads, the same bytes everywhere. Then the journals (which
// hold the compressed pieces' offsets and lengths) and data.pack are the same on every machine.
//
// The Runs (native/core/tests/data/stored_runs/<name>.journal.jsonl, and runs.json with each Run's
// data.pack's length and sha256), all of format v7 (#628; `computed_v6.journal.jsonl` beside them
// is `computed` as the code before format v7 wrote it, kept for the core's tests of a Run of format
// v6, and is not written here):
//   from_zero    runAndStore of tick_core's `small_replay` (a day), saved points every 360 minutes
//   no_points    the same without saved points but the end's (saveEvery 0)
//   computed     a Run to compute (compute_run.mjs, the Run the site offered until #411): its
//                "run" line and the sample's "export" piece copied, then computed in chunks to a
//                target between saved
//                points (paused) and on to the end
//   fork_parent  the branch `main` of interventions.json's world, computed to the end
//   fork         a branch made by an intervention (js/interventions.mjs) on fork_parent at minute
//                400, computed to the end: it reads fork_parent's pieces up to its saved point at
//                360 and stores its own from there
//   stopped      another Run to compute beside `computed` (#476): stopped after two chunks (a saved
//                point where it got to), then left `running` with a line cut short after its head
//                as a page closed in the middle leaves it, recovered as `interrupted`, computed on
//                to the end (the line cut off first), and a question's turn kept after its end
// Each Run also reads back to its digests (`readAndVerify`). The records of the two Projects
// (`computed`'s and the forks') are kept too, in records.json by path: the native store
// (native/store, #426) writes the same records for the same Runs. Both write them through the
// core's computing procedure (`sheltersim_core::compute`, #476).
//
// Each Run is also sought (`RunReader.seek`, the core's `Seeker`, #501) to its first minute and the
// one after, each saved point and 7 minutes after it, and its end: seeks.json keeps the world's
// digests there (its state digest, its metric samples' digest and the sha256 of its parts'
// digests), with the minute each was computed from. The store's reader seeks the same Runs to the
// same digests (native/store/tests/browser_runs.rs). The fork's seeks restore its own saved
// points with its parent's log and samples, read through the chain.

import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { createRequire } from "node:module";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const pkg = process.argv[2];
if (!pkg) {
  console.error("usage: node node_stored_runs.mjs PKG_DIR [--write]");
  process.exit(2);
}
const write = process.argv.includes("--write");
const require = createRequire(import.meta.url);
const wasm = require(join(resolve(pkg), "sheltersim_wasm.js"));
const here = dirname(fileURLToPath(import.meta.url));
const data = join(here, "..", "..", "core", "tests", "data");
const out = join(data, "stored_runs");
const encoder = new TextEncoder();
const decoder = new TextDecoder();
// The line a page closed in the middle left cut short, and the question's turn kept (`stopped`).
const TORN = '{"kind":"log_block","offset":1';
const TURN = '{"answer":"a","question":"q"}';
// The model versions the fixtures' Runs record: the engine's items.
const engine = JSON.parse(wasm.engineSignatures());

/// deflate-raw of stored blocks (RFC 1951, BTYPE 00): at most 65535 bytes each, the last BFINAL.
function storedDeflate(bytes) {
  const blocks = Math.max(1, Math.ceil(bytes.length / 65535));
  const output = new Uint8Array(bytes.length + 5 * blocks);
  let at = 0;
  for (let block = 0; block < blocks; block++) {
    const chunk = bytes.subarray(block * 65535, Math.min(bytes.length, (block + 1) * 65535));
    output[at] = block === blocks - 1 ? 1 : 0;
    output[at + 1] = chunk.length & 0xff;
    output[at + 2] = chunk.length >> 8;
    output[at + 3] = ~chunk.length & 0xff;
    output[at + 4] = (~chunk.length >> 8) & 0xff;
    output.set(chunk, at + 5);
    at += 5 + chunk.length;
  }
  return output;
}

globalThis.CompressionStream = class extends TransformStream {
  constructor(format) {
    if (format !== "deflate-raw") throw new Error(`the stand-in compresses deflate-raw only, not ${format}`);
    const chunks = [];
    super({
      transform(chunk) {
        chunks.push(new Uint8Array(chunk));
      },
      flush(controller) {
        const all = new Uint8Array(chunks.reduce((sum, chunk) => sum + chunk.length, 0));
        let at = 0;
        for (const chunk of chunks) {
          all.set(chunk, at);
          at += chunk.length;
        }
        controller.enqueue(storedDeflate(all));
      },
    });
  }
};

const store = await import(join(here, "..", "js", "project_store.mjs"));
const runs = await import(join(here, "..", "js", "run_store.mjs"));
const api = await import(join(here, "..", "js", "browser_api.mjs"));
const compute = await import(join(here, "..", "js", "compute.mjs"));
const { COMPUTE_RUN, makeComputeRun } = await import(join(here, "compute_run.mjs"));

let failures = 0;
const check = (ok, message) => {
  if (!ok) {
    console.log(`  ${message}`);
    failures += 1;
  }
};

/// A Run's files: its journal's text and its data.pack.
const made = new Map();
/// The stores of the Projects whose records records.json keeps.
const trees = [];

async function verified(name, backend, parent = null) {
  const back = await runs.readAndVerify({ wasm, backend, parent });
  check(back.complete && back.verified && !back.torn, `${name}: does not read back (${back.mismatches})`);
}

// from_zero, no_points and the formats derived from them.
const tick = readFileSync(join(data, "tick_core.json"));
for (const [name, saveEvery] of [["from_zero", 360], ["no_points", 0]]) {
  const backend = runs.memoryBackend();
  await runs.runAndStore({ wasm, exportBytes: tick, world: "small_replay", backend, ticks: 50, saveEvery });
  await verified(name, backend);
  made.set(name, { journal: decoder.decode(backend.files.get("journal.jsonl")), data: backend.files.get("data.pack") });
}

// computed: the Run to compute, beside a sample computed with runAndStore.
{
  const tree = store.memoryTree();
  trees.push(tree);
  const probe = wasm.Simulation.fromWorlds(tick, "small_replay");
  const duration = probe.duration();
  probe.free();
  await store.createProject(tree, "p1");
  const scenarioBytes = encoder.encode(`{"duration_minutes":${duration},"id":"trial","seed":7}`);
  await store.saveScenario(tree, "p1", { scenarioBytes, scenarioHash: await store.sha256Hex(scenarioBytes) });
  await store.createRun(tree, "p1", { runId: "r-sample", scenarioId: "trial", scenarioVersion: 1, seed: 7, modelVersions: engine, evidenceBytes: encoder.encode('{"schema_version":1}'), createdAt: "2026-11-15T01:30:00Z" });
  await store.computeBranch({ wasm, tree, projectId: "p1", runId: "r-sample", branchId: "main", run: { exportBytes: tick, world: "small_replay", ticks: 120 } });
  await store.setRunStatus(tree, "p1", "r-sample", "completed");
  await makeComputeRun({ wasm, tree, projectId: "p1" });
  const browser = new api.BrowserApi({ wasm, tree, chunkTicks: 60 });
  const base = `/api/v1/projects/p1/runs/${COMPUTE_RUN}`;
  for (const target of [360 + 140, duration]) {
    const answer = await browser.answer({ method: "POST", path: `${base}/resume`, body: JSON.stringify({ branch_id: "main", target_minute: target }) });
    check(answer.status === 200, `computed: resume to ${target}: ${answer.body}`);
    for (const job of [...browser.computing.jobs.values()]) await job.finished;
  }
  browser.close();
  const record = await store.branchRecord(tree, "p1", COMPUTE_RUN, "main");
  check(record.status === "completed" && record.computed_until === duration, `computed: ${JSON.stringify(record)}`);
  const backend = await store.branchBackend(tree, "p1", COMPUTE_RUN, "main");
  await verified("computed", backend);
  const folder = ["p1", "runs", COMPUTE_RUN, "branches", "main"];
  made.set("computed", { journal: decoder.decode(await tree.read([...folder, "journal.jsonl"])), data: await tree.read([...folder, "data.pack"]) });

  // stopped: stopped after two chunks (the fourth pause before a task of the computation asks it
  // to stop), interrupted with a line cut short after its head, recovered, computed to the end,
  // and a question's turn kept.
  const STOPPED = "run-stopped";
  await makeComputeRun({ wasm, tree, projectId: "p1", runId: STOPPED });
  let pauses = 0;
  const stopping = new api.BrowserApi({
    wasm,
    tree,
    chunkTicks: 60,
    pause: () => {
      pauses += 1;
      if (pauses === 4) for (const job of stopping.computing.jobs.values()) job.cancel = true;
      return Promise.resolve();
    },
  });
  const at = `/api/v1/projects/p1/runs/${STOPPED}`;
  const resume = async (browser) => {
    const answer = await browser.answer({ method: "POST", path: `${at}/resume`, body: JSON.stringify({ branch_id: "main", target_minute: duration }) });
    check(answer.status === 200, `stopped: resume: ${answer.body}`);
    for (const job of [...browser.computing.jobs.values()]) await job.finished;
  };
  await resume(stopping);
  stopping.close();
  const paused = await store.branchRecord(tree, "p1", STOPPED, "main");
  check(paused.status === "paused" && paused.computed_until === 120, `stopped: ${JSON.stringify(paused)}`);
  const stoppedBackend = await store.branchBackend(tree, "p1", STOPPED, "main");
  const journalFile = await stoppedBackend.open("journal.jsonl");
  journalFile.write(encoder.encode(TORN), journalFile.size());
  journalFile.close();
  await store.writeBranch(tree, "p1", STOPPED, { ...paused, status: "running" });
  await store.setRunStatus(tree, "p1", STOPPED, "running");
  const recovered = await compute.recoverInterrupted({ wasm, tree, branchLock: async () => () => {} });
  check(recovered.join() === `p1/${STOPPED}/main`, `stopped: recovered ${recovered}`);
  const going = new api.BrowserApi({ wasm, tree, chunkTicks: 60 });
  await resume(going);
  going.close();
  await store.keepTurn(wasm, tree, "p1", STOPPED, "main", encoder.encode(TURN));
  const ended = await store.branchRecord(tree, "p1", STOPPED, "main");
  check(ended.status === "completed" && ended.computed_until === duration, `stopped: ${JSON.stringify(ended)}`);
  await verified("stopped", stoppedBackend);
  const stoppedFolder = ["p1", "runs", STOPPED, "branches", "main"];
  made.set("stopped", { journal: decoder.decode(await tree.read([...stoppedFolder, "journal.jsonl"])), data: await tree.read([...stoppedFolder, "data.pack"]) });
}

// fork: a branch made by an intervention at minute 400, computed to the end.
{
  const raw = readFileSync(join(data, "interventions.json"));
  const fixture = JSON.parse(raw.toString("utf8"));
  const { project_id: projectId, run_id: runId, seed, model_versions: modelVersions } = fixture.run;
  const tree = store.memoryTree();
  trees.push(tree);
  await store.createProject(tree, projectId);
  const scenarioBytes = encoder.encode(fixture.scenario_json);
  const scenario = await store.saveScenario(tree, projectId, { scenarioBytes, scenarioHash: await store.sha256Hex(scenarioBytes) });
  await store.createRun(tree, projectId, { runId, scenarioId: scenario.scenario_id, scenarioVersion: scenario.scenario_version, seed, modelVersions, evidenceBytes: encoder.encode('{"schema_version":1}'), createdAt: "2026-11-15T01:30:00Z" });
  await store.computeBranch({ wasm, tree, projectId, runId, branchId: "main", run: { exportBytes: raw, world: "interventions", ticks: 60 } });
  await store.setRunStatus(tree, projectId, runId, "completed");
  const browser = new api.BrowserApi({ wasm, tree });
  const base = `/api/v1/projects/${projectId}/runs/${runId}`;
  const post = (path, body) => browser.answer({ method: "POST", path: `${base}${path}`, body: JSON.stringify(body) });
  const preview = JSON.parse((await post("/branches/main/intervention-preview", { minute: 400, text: "7:00 toilet_01 outage" })).body);
  check(preview.can_apply === true, `fork: the preview cannot be applied: ${JSON.stringify(preview).slice(0, 300)}`);
  const applied = await post("/branches/main/intervention-apply", { approved: true, approved_program_hash: preview.approved_program_hash, child_id: "c1", preview_id: preview.preview_id });
  check(applied.status === 200, `fork: apply: ${applied.body.slice(0, 300)}`);
  const resumed = await post("/resume", { branch_id: "c1", target_minute: fixture.run.minutes });
  check(resumed.status === 200, `fork: resume: ${resumed.body}`);
  for (const job of [...browser.computing.jobs.values()]) await job.finished;
  browser.close();
  const backend = await store.branchBackend(tree, projectId, runId, "c1");
  await verified("fork", backend, store.runBackends(tree, projectId, runId));
  for (const [name, branch] of [["fork_parent", "main"], ["fork", "c1"]]) {
    const folder = [projectId, "runs", runId, "branches", branch];
    made.set(name, { journal: decoder.decode(await tree.read([...folder, "journal.jsonl"])), data: await tree.read([...folder, "data.pack"]) });
  }
}

// The seeks of each Run (see the top).
const seeks = {};
for (const [name, { journal, data: pack }] of made) {
  const backendOf = (files) => runs.memoryBackend(new Map([["journal.jsonl", encoder.encode(files.journal)], ["data.pack", files.data.slice()]]));
  const parent = name === "fork" ? async () => backendOf(made.get("fork_parent")) : null;
  const reader = await runs.RunReader.open({ wasm, backend: backendOf({ journal, data: pack }), parent });
  try {
    const [first, duration] = [reader.forkMinute(), reader.duration()];
    const saved = reader.savedPoints().map((line) => line.minute);
    const minutes = [...new Set([first, first + 1, ...saved, ...saved.map((minute) => minute + 7), duration])].filter((minute) => minute <= duration).sort((a, b) => a - b);
    seeks[name] = [];
    for (const minute of minutes) {
      const { simulation, from, base } = await reader.seek(minute);
      try {
        const parts = wasm.sha256Hex(encoder.encode(simulation.part_digests_json()));
        seeks[name].push({ minute, from, base, state: simulation.stateDigest(), metrics: simulation.metrics_digest(), parts });
      } finally {
        simulation.free();
      }
    }
  } finally {
    reader.close();
  }
}
const seeksText = `${JSON.stringify(seeks, null, 2)}\n`;

const summary = {};
for (const [name, { journal, data: pack }] of made) {
  summary[name] = { journal_sha256: wasm.sha256Hex(encoder.encode(journal)), data_bytes: pack.length, data_sha256: wasm.sha256Hex(pack) };
}
const summaryText = `${JSON.stringify(summary, null, 2)}\n`;
// The records of the Projects, by path: every record file but the working files (drafts) and the
// Scenarios' texts (the bytes given, whose sha256 their records hold).
const RECORD = /^[^/]+\/(project\.json|scenarios\/[^/]+\/v[0-9]+\.json|runs\/[^/]+\/(run|evidence)\.json|runs\/[^/]+\/branches\/[^/]+\/branch\.json)$/;
const records = {};
for (const tree of trees) {
  for (const [path, { bytes, length }] of [...tree.files].sort(([a], [b]) => (a < b ? -1 : a > b ? 1 : 0))) {
    if (RECORD.test(path)) records[path] = decoder.decode(bytes.subarray(0, length));
  }
}
const recordsText = `${JSON.stringify(records, null, 2)}\n`;
if (write) {
  mkdirSync(out, { recursive: true });
  for (const [name, { journal }] of made) writeFileSync(join(out, `${name}.journal.jsonl`), journal);
  writeFileSync(join(out, "runs.json"), summaryText);
  writeFileSync(join(out, "records.json"), recordsText);
  writeFileSync(join(out, "seeks.json"), seeksText);
  console.log(`wrote ${made.size} Runs to ${out}`);
} else {
  for (const [name, { journal }] of made) {
    let committed = null;
    try {
      committed = readFileSync(join(out, `${name}.journal.jsonl`), "utf8");
    } catch {
      check(false, `${name}: no committed journal`);
      continue;
    }
    if (committed !== journal) {
      const lines = journal.split("\n");
      const wanted = committed.split("\n");
      const at = lines.findIndex((line, index) => line !== wanted[index]);
      check(false, `${name}: the journal is not the committed one from line ${at + 1}\n    made:      ${(lines[at] ?? "").slice(0, 300)}\n    committed: ${(wanted[at] ?? "").slice(0, 300)}`);
    }
  }
  const committed = JSON.parse(readFileSync(join(out, "runs.json"), "utf8"));
  for (const [name, entry] of Object.entries(summary)) {
    check(JSON.stringify(committed[name]) === JSON.stringify(entry), `${name}: ${JSON.stringify(entry)}, not the committed ${JSON.stringify(committed[name])}`);
  }
  check(Object.keys(committed).length === Object.keys(summary).length, `runs.json names ${Object.keys(committed)}`);
  let committedSeeks = null;
  try {
    committedSeeks = readFileSync(join(out, "seeks.json"), "utf8");
  } catch {
    check(false, "no committed seeks.json");
  }
  if (committedSeeks !== null) {
    const wanted = JSON.parse(committedSeeks);
    for (const name of new Set([...Object.keys(wanted), ...Object.keys(seeks)])) {
      check(JSON.stringify(wanted[name] ?? null) === JSON.stringify(seeks[name] ?? null), `seeks.json: ${name} is ${JSON.stringify(seeks[name] ?? null).slice(0, 300)}, not the committed one`);
    }
  }
  let committedRecords = null;
  try {
    committedRecords = readFileSync(join(out, "records.json"), "utf8");
  } catch {
    check(false, "no committed records.json");
  }
  if (committedRecords !== null) {
    const wanted = JSON.parse(committedRecords);
    for (const path of new Set([...Object.keys(wanted), ...Object.keys(records)])) {
      check(wanted[path] === records[path], `records.json: ${path} is ${JSON.stringify(records[path] ?? null)}, not the committed ${JSON.stringify(wanted[path] ?? null)}`);
    }
  }
}

if (failures > 0) {
  console.error(`node_stored_runs: ${failures} problem(s)`);
  process.exit(1);
}
console.log(`node_stored_runs: ok (${[...made.keys()].join(", ")}${write ? ", written" : ", the committed bytes"})`);
