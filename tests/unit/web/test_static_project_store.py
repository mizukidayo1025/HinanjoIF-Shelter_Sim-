"""Writing a record in the origin private file system (native/wasm/js/project_store.mjs)."""

import shutil
import subprocess
from pathlib import Path

import pytest

# A folder of the origin private file system, as the browser gives it: a synchronous access
# handle writes the file in place (truncate takes effect at once), and a writable stream writes a
# swap file that replaces the file only when it is closed (aborted, it leaves the file as it was).
# `faults.noWritable` takes the writable stream away, as in a Worker of a browser without one.
FAKE_OPFS = r"""
class NotFound extends Error {
  constructor() { super("not found"); this.name = "NotFoundError"; }
}
class Quota extends Error {
  constructor() { super("quota"); this.name = "QuotaExceededError"; }
}
export const faults = { failNextWrite: false, noWritable: false };
const failing = () => {
  if (!faults.failNextWrite) return false;
  faults.failNextWrite = false;
  return true;
};
const joined = (head, tail, at) => {
  const next = new Uint8Array(Math.max(at + tail.length, head.length));
  next.set(head);
  next.set(tail, at);
  return next;
};
class FileHandle {
  constructor(name) { this.kind = "file"; this.name = name; this.bytes = new Uint8Array(0); }
  async getFile() {
    const bytes = this.bytes.slice();
    return { size: bytes.length, arrayBuffer: async () => bytes.buffer };
  }
  async createSyncAccessHandle() {
    const file = this;
    return {
      truncate(size) { file.bytes = file.bytes.slice(0, size); },
      write(bytes, { at }) {
        if (failing()) throw new Quota();
        file.bytes = joined(file.bytes, bytes, at);
        return bytes.length;
      },
      flush() {},
      close() {},
    };
  }
  get createWritable() { return faults.noWritable ? undefined : this.writable; }
  async writable() {
    const file = this;
    let swap = new Uint8Array(0);
    return {
      async write(bytes) {
        if (failing()) throw new Quota();
        swap = joined(swap, bytes, swap.length);
      },
      async close() { file.bytes = swap; },
      async abort() { swap = null; },
    };
  }
}
export class DirHandle {
  constructor(name = "") { this.kind = "directory"; this.name = name; this.entries = new Map(); }
  entry(name, create, Kind) {
    let entry = this.entries.get(name);
    if (!entry) {
      if (!create) throw new NotFound();
      entry = new Kind(name);
      this.entries.set(name, entry);
    }
    return entry;
  }
  async getDirectoryHandle(name, { create = false } = {}) {
    return this.entry(name, create, DirHandle);
  }
  async getFileHandle(name, { create = false } = {}) {
    return this.entry(name, create, FileHandle);
  }
  async *values() { yield* this.entries.values(); }
  async *keys() { yield* this.entries.keys(); }
  async removeEntry(name) { if (!this.entries.delete(name)) throw new NotFound(); }
}
"""

SCRIPT = r"""
import assert from "node:assert/strict";
import { pathToFileURL } from "node:url";
const [storePath, fakePath, mode] = process.argv.slice(2);
const store = await import(pathToFileURL(storePath).href);
const { DirHandle, faults } = await import(pathToFileURL(fakePath).href);
// The API's Worker is a dedicated Worker, where a file has a synchronous access handle too;
// "worker-sync-only" is one whose files have no writable stream.
if (mode !== "window") globalThis.WorkerGlobalScope = class {};
faults.noWritable = mode === "worker-sync-only";
const tree = store.opfsTree(new DirHandle());
const enc = new TextEncoder();
const scenarioBytes = enc.encode('{"id":"trial","seed":7}');
const scenarioHash = await store.sha256Hex(scenarioBytes);
await store.createProject(tree, "p1");
await store.saveScenario(tree, "p1", { scenarioBytes, scenarioHash });
await store.createRun(tree, "p1", {
  runId: "r1",
  scenarioId: "trial",
  scenarioVersion: 1,
  seed: 7,
  modelVersions: {},
  evidenceBytes: enc.encode('{"schema_version":1}'),
  createdAt: "2026-11-15T01:30:00Z",
});
const saved = await store.writeBranch(tree, "p1", "r1", {
  branch_id: "main",
  parent_branch_id: null,
  fork_minute: 0,
  computed_until: 360,
  checkpoint_hash: "a".repeat(64),
  status: "running",
});
// The next saved point: the write fails after the file was opened (the quota, or the Worker ends).
const quota = { name: "QuotaExceededError" };
const next = { ...saved, computed_until: 720, checkpoint_hash: "b".repeat(64) };
faults.failNextWrite = true;
await assert.rejects(store.writeBranch(tree, "p1", "r1", next), quota);
faults.failNextWrite = true;
await assert.rejects(store.setRunStatus(tree, "p1", "r1", "completed"), quota);
// A write that did not finish leaves the record as it was.
const read = async (reading) => {
  try {
    return await reading();
  } catch (error) {
    return `ERROR ${error.message}`;
  }
};
const branch = await read(() => store.branchRecord(tree, "p1", "r1", "main"));
const run = await read(async () => (await store.stepRecords(tree).runRecord("p1", "r1")).status);
console.log(JSON.stringify({ mode, branch, run }));
assert.deepEqual(branch, saved, "branch.json after a failed write");
assert.equal(run, "queued", "run.json after a failed write");
// A write that finishes replaces the record, a shorter one too.
const paused = await store.writeBranch(tree, "p1", "r1", { ...saved, status: "paused" });
const after = await store.branchRecord(tree, "p1", "r1", "main");
assert.deepEqual(after, paused, "branch.json after a write");
"""


@pytest.mark.parametrize("mode", ["window", "worker", "worker-sync-only"])
def test_a_failed_write_leaves_the_record_as_it_was(tmp_path, mode):
    """A record written again (branch.json at a saved point, run.json's status) whose write fails
    keeps the record it had: the Run still opens at its last saved point (#638). In the API's
    Worker too, the record is written beside the file (a writable stream) and takes its place only
    when the write ends; without one, the new bytes are written before the file is cut."""
    node = shutil.which("node")
    if node is None:
        pytest.skip("Node is required to run project_store.mjs")
    store = Path("native/wasm/js/project_store.mjs").resolve()
    fake = tmp_path / "fake_opfs.mjs"
    fake.write_text(FAKE_OPFS, encoding="utf-8")
    script = tmp_path / "check.mjs"
    script.write_text(SCRIPT, encoding="utf-8")
    done = subprocess.run(
        [node, str(script), str(store), str(fake), mode],
        capture_output=True,
        text=True,
        encoding="utf-8",
        check=False,
    )
    print(done.stdout)
    print(done.stderr)
    assert done.returncode == 0, done.stdout + done.stderr
