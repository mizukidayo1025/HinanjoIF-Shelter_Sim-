// The Scenario screen's routes in the browser (Issue #301, under #285): `POST {project}/scenario-preview`,
// `POST {project}/scenario-approve` and `POST {project}/runs`, answered as the Python server answers
// them without an API key (src/sheltersim/web/workspace.py, web/projects.py).
//
// - preview: the text is read by the core (`parseScenarioText`, #294) or the form's request
//   validated by it (`scenarioRequest`, #295); the regional research is research.mjs's (#300);
//   the Scenario is built by the core (`buildScenario`, #299). The answer is Python's: the
//   Scenario, `approved_hash`, `can_start`, `approval_blockers`, `warnings`, `research`,
//   `request`, `llm_usage` (offline: no request, no cost), `draft_id`, `facility_design`,
//   `geometry_hash`, `preview_id`. The preview is kept as Python keeps it, a draft
//   (`<project>/drafts/<preview>/v1.json` and `current.json`), and the preparation account in
//   `<project>/preparation.json`. Python's usage ledger (`usage/<account>.json`) is not written:
//   no screen route reads it.
//   With the relay's passphrase (`llm`, the home's 「API を有効にする」, #420), the text is read as
//   Python reads it with the LLM (#421): the site's relay (deploy/workers/relay.mjs) asks for the
//   task `scenario_text` and the core reads the answer (`parseScenarioTextAnswer`: the answer
//   checked against the task's schema, read back and merged with the rules' values; source
//   `prepare_llm`, or the rules' fallback). When the relay cannot answer (no passphrase it lets in,
//   the day's cap reached, the API unreachable), the preview fails with the relay's reason (#583:
//   with the API on, the text is not read by the rules instead; the screen's form makes the same
//   Scenario without the text). When the answer holds a condition the browser does not compute,
//   the text is read without it, as offline, and the answer's `warnings` say why first.
//   `llm_usage` is the record mode's (the call and its cost); the call's record (model,
//   prompt version, tokens, cost, outcome) is kept in the preparation account (`llm_calls`), which
//   the Run is bound to on approval. The passphrase is never stored.
// - approve: the draft read back and checked as Python checks it; the Scenario saved
//   (project_store.mjs's `saveScenario`) and the Run created through `runs`.
// - runs: the Run's record with its `model_versions` and evidence (the core's `modelVersions`,
//   `runEvidence`), and its branch `main` at minute 0: a stored Run (run_store.mjs) holding the
//   world at minute 0 the core builds (`initialEntry`, #249), and the branch's record (its
//   `checkpoint_hash` the head of that stored Run, as compute.mjs writes it; no status yet, as
//   the server's branch without a computation has none). The browser computes
//   the Run on `resume` (compute.mjs).
//
// What Python reads that the screen never sends (a selected shelter, e-Stat selections, a target
// date, a weather area, an execution mode other than offline) is refused as `browser_unsupported`.
// An imported plan or geometry (`plan_override`, `geometry_id`) is an unknown field to both since
// #376. Values are written as Python's JSON: the core's bytes are put in as they
// are, never parsed and written again by JS.

import { hazardKinds, integrateOpenData } from "./open_data.mjs";
import { ApiError } from "./api_answers.mjs";
import * as store from "./project_store.mjs";
import { BrowserUnsupported, PyFloat, pyJson, pyStrip, research, researchRequest } from "./research.mjs";
import { sameOriginFetch } from "./relay_link.mjs";
import { SAVE_EVERY } from "./run_store.mjs";

const encoder = new TextEncoder();
const decoder = new TextDecoder();
/// `ArtifactStore.DRAFT_BYTES`.
export const DRAFT_BYTES = 8 * 1024 * 1024;
const UNSUPPORTED = "ブラウザー版では未対応です";
const PREVIEW_OPTIONAL = [
  "request",
  "estat_stats_data_id",
  "estat_area_code",
  "estat_period_code",
  "estat_category_codes",
  "selected_shelter_id",
  "draft_id",
  "target_date",
  "weather_area_code",
];
const ID = /^[A-Za-z0-9][A-Za-z0-9._:-]{0,63}$/;

const refused = (message) => new store.ProjectStoreError(message);
/// The relay's task that reads a Scenario text (deploy/workers/relay_tasks.mjs).
const RELAY_TASK = "/llm/v1/tasks/scenario_text";
/// `fetch` of a path of the site the Worker is served from.
const unsupported = (what) => new ApiError(409, `${UNSUPPORTED}（${what}）`, "browser_unsupported");
const invalid = () => new ApiError(400, "invalid project request");
/// The preview's failure when the relay does not answer: its reason, and how to go on.
const relayFailure = (status, why, code) =>
  new ApiError(status, `AIで文章を読み取れませんでした：${why} 文章を消すと、項目だけでプレビューできます。`, code);

/// JSON text put into Python's JSON as it is.
export class RawJson {
  constructor(text) {
    this.text = text;
  }
}

/// `pyJson` with `RawJson` pieces.
export function answerJson(value) {
  if (value instanceof RawJson) return value.text;
  if (value instanceof PyFloat || value === null || typeof value !== "object") return pyJson(value);
  if (Array.isArray(value)) return `[${value.map(answerJson).join(",")}]`;
  return `{${Object.keys(value)
    .sort()
    .map((key) => `${JSON.stringify(key)}:${answerJson(value[key])}`)
    .join(",")}}`;
}

/// `fields(document, required, optional)` of web/projects.py.
function fields(document, required, optional = []) {
  const keys = Object.keys(document);
  if (keys.some((key) => !required.includes(key) && !optional.includes(key)) || required.some((key) => !keys.includes(key))) {
    throw refused("request fields do not match this operation");
  }
}

/// The JSON of a POST body: an object, or the server's 400.
export function bodyDocument(body) {
  let document;
  try {
    document = JSON.parse(body ?? "");
  } catch {
    throw invalid();
  }
  if (document === null || typeof document !== "object" || Array.isArray(document)) throw refused("project request must be an object");
  return document;
}

/// A core error (`invalid: …` / `unsupported: …` / `builder_refused: …`) as the server's answer.
function coreError(error, what) {
  const message = String(error?.message ?? error);
  if (message.startsWith("unsupported: ") || message.startsWith("browser_unsupported: ")) return unsupported(what);
  if (message.startsWith("invalid: ") || message.startsWith("builder_refused: ")) return invalid();
  return error;
}

// JSON.parse drops the distinction between integer and float fields. Restore it for the
// recorded cost before updating an account with answerJson, including when the cost is zero.
function decodePreparation(bytes) {
  return JSON.parse(decoder.decode(bytes), (key, value) =>
    key === "estimated_cost_usd" && typeof value === "number" ? new PyFloat(value) : value);
}

const truthy = (value) =>
  value !== undefined && value !== null && value !== false && value !== 0 && value !== "" && !(Array.isArray(value) && value.length === 0) && !(typeof value === "object" && !Array.isArray(value) && Object.keys(value).length === 0);

/// Return the original bytes of a top-level JSON member, preserving numeric spelling.
export function rawMember(text, key) {
  const marker = `${JSON.stringify(key)}:`;
  let depth = 0;
  let inString = false;
  let start = -1;
  for (let index = 0; index < text.length; index += 1) {
    const char = text[index];
    if (inString) {
      if (char === "\\") index += 1;
      else if (char === '"') inString = false;
      continue;
    }
    if (depth === 1 && start >= 0 && (char === "," || char === "}")) {
      return text.slice(start, index);
    }
    if (char === '"') {
      if (depth === 1 && (text[index - 1] === "{" || text[index - 1] === ",")
        && text.startsWith(marker, index)) {
        start = index + marker.length;
      }
      inString = true;
    } else if (char === "{" || char === "[") {
      depth += 1;
    } else if (char === "}" || char === "]") {
      depth -= 1;
    }
  }
  throw new Error(`no top-level member ${key}`);
}

/// A uuid4's hex (Python's `uuid.uuid4().hex`).
export function uuidHex() {
  return crypto.randomUUID().replaceAll("-", "");
}

const bytesOf = (value) => (value instanceof Uint8Array ? value : encoder.encode(value));

/// `sha256(canonical(value))` of a Python document (`storage.projects.digest`) of its JSON text.
const digestOf = (wasm, text) => wasm.sha256Hex(encoder.encode(text));

export class ScenarioRoutes {
  /// `wasm`: the core's module; `tree`: the store; `shelterIndex()`: the site's GSI shelter index
  /// (research.mjs's), or null; `shelterRows(code)`: the site's rows of a code of it (research.mjs's);
  /// `fetchJson`: the address search (research.mjs's default when undefined); `now()` and
  /// `newId()`: the clock and uuid4's hex (fixed in tests).
  /// `relay(path, init)`: a request to the site's LLM relay (same origin; tests answer it).
  constructor({ wasm, tree, shelterIndex, shelterRows, regionData, nationalRegion, staticLookup, fetchJson, now = () => new Date(), newId = uuidHex, relay = sameOriginFetch }) {
    Object.assign(this, { wasm, tree, shelterIndex, shelterRows, regionData, nationalRegion, staticLookup, fetchJson, now, newId, relay });
  }

  // ---- The text read with the LLM (#421) ----

  /// The text read with the relay's answer: `{ parsedText, usage, note, call }`, or
  /// `{ failure, call }` (an `ApiError` with the reason) when the relay does not answer. An answer
  /// with a condition the browser does not compute leaves the offline read (`parseScenarioText`)
  /// with a note of why.
  async readWithLlm(text, passphrase) {
    const offline = () => this.wasm.parseScenarioText(text);
    const usage = (count, spent) => ({ mode: "record", api_request_count: count, spent_usd: new PyFloat(spent) });
    let response;
    let body = null;
    try {
      response = await this.relay(RELAY_TASK, {
        method: "POST",
        headers: { Authorization: `Bearer ${passphrase}`, "Content-Type": "application/json" },
        body: JSON.stringify({ input: { text } }),
      });
      body = await response.json().catch(() => null);
    } catch {
      return { failure: relayFailure(502, "AIの中継に接続できませんでした。", "llm_relay_unreachable"), call: { outcome: "relay_unreachable" } };
    }
    if (!response.ok || typeof body?.output_text !== "string") {
      const code = typeof body?.code === "string" ? body.code : `http_${response.status}`;
      const why = typeof body?.error === "string" ? body.error : `中継が答えませんでした（HTTP ${response.status}）。`;
      return { failure: relayFailure(response.ok ? 502 : response.status, why, code), call: { outcome: code } };
    }
    const cost = Number(body.usage?.cost_usd) || 0;
    const call = {
      stage: "prepare",
      model_id: String(body.model ?? ""),
      prompt_version: String(body.prompt_version ?? ""),
      schema_version: 1,
      outcome: "recorded",
      api_request_count: 1,
      input_tokens: Number(body.usage?.input_tokens) || 0,
      output_tokens: Number(body.usage?.output_tokens) || 0,
      estimated_cost_usd: new PyFloat(cost),
    };
    try {
      const parsedText = this.wasm.parseScenarioTextAnswer(text, body.output_text);
      return { parsedText, usage: usage(1, cost), note: null, call: { ...call, fallback_used: JSON.parse(parsedText).source !== "prepare_llm" } };
    } catch (error) {
      if (!String(error?.message ?? error).startsWith("unsupported: the AI's")) throw error;
      return {
        parsedText: offline(),
        usage: usage(1, cost),
        note: "AIが読み取った条件に、ブラウザー版ではまだ計算できないもの（人口の条件、施設の区画、運用の予定など）があったため、AIの読み取りを使わずに読み取りました。",
        call: { ...call, fallback_used: true, error_kind: "browser_unsupported" },
      };
    }
  }

  /// Adds a call's record to the pending preparation account `accountId`.
  async recordCall(projectId, accountId, call) {
    const path = [projectId, "preparation.json"];
    const bytes = await this.tree.read(path);
    if (bytes === null) return;
    const account = decodePreparation(bytes);
    if (account.account_id !== accountId || account.status !== "pending") return;
    const calls = Array.isArray(account.llm_calls) ? account.llm_calls : [];
    await this.tree.write(path, encoder.encode(`${answerJson({ ...account, llm_calls: [...calls, call] })}\n`));
  }

  // ---- The preparation account (workspace.py's `_preparation_account`, `_bind_preparation`) ----

  async preparationAccount(projectId, requested) {
    if (requested !== undefined && requested !== null) {
      if (typeof requested !== "string" || !ID.test(requested)) throw refused("invalid artifact identifier");
      return requested;
    }
    const path = [projectId, "preparation.json"];
    const bytes = await this.tree.read(path);
    if (bytes !== null) {
      const pending = JSON.parse(decoder.decode(bytes));
      if (pending.status === "pending") return pending.account_id;
    }
    const accountId = this.newId();
    await this.tree.write(path, encoder.encode(`${answerJson({ schema_version: 1, account_id: accountId, status: "pending" })}\n`));
    return accountId;
  }

  async bindPreparation(projectId, accountId, runId) {
    const path = [projectId, "preparation.json"];
    const bytes = await this.tree.read(path);
    if (bytes === null) return;
    const pending = decodePreparation(bytes);
    if (pending.account_id === accountId) {
      await this.tree.write(path, encoder.encode(`${answerJson({ ...pending, status: "bound", run_id: runId })}\n`));
    }
  }

  // ---- Drafts (storage/artifacts.py's `save_draft`, `draft`) ----

  async saveDraft(projectId, draftId, kind, contentText) {
    if (encoder.encode(contentText).length > DRAFT_BYTES) throw refused("draft_capacity_exceeded");
    const folder = [projectId, "drafts", draftId];
    if ((await this.tree.read([...folder, "current.json"])) !== null) throw refused("draft_conflict: reload the current revision");
    const record = { schema_version: 1, draft_id: draftId, kind, revision: 1, content_hash: digestOf(this.wasm, contentText) };
    const recordText = answerJson({ ...record, content: new RawJson(contentText) });
    await this.tree.write([...folder, "v1.json"], encoder.encode(`${recordText}\n`));
    await this.tree.write([...folder, "current.json"], encoder.encode(`${answerJson(record)}\n`));
  }

  async draft(projectId, draftId) {
    if (typeof draftId !== "string" || !ID.test(draftId)) throw refused("invalid artifact identifier");
    const pointer = await this.tree.read([projectId, "drafts", draftId, "current.json"]);
    if (pointer === null) throw refused("saved artifact is missing or corrupt");
    const { revision, content_hash: hash } = JSON.parse(decoder.decode(pointer));
    const bytes = await this.tree.read([projectId, "drafts", draftId, `v${revision}.json`]);
    if (bytes === null) throw refused("saved artifact is missing or corrupt");
    const text = decoder.decode(bytes).trimEnd();
    const record = JSON.parse(text);
    // The content's own bytes (its numbers as Python wrote them): what follows "content": in the
    // record's sorted JSON, up to the next key.
    const start = text.indexOf('"content":') + '"content":'.length;
    const end = text.lastIndexOf(',"content_hash":');
    const contentText = text.slice(start, end);
    if (digestOf(this.wasm, contentText) !== hash) throw refused("draft_integrity_mismatch");
    return { record, contentText };
  }

  // ---- POST {project}/scenario-preview ----

  async preview(projectId, document, { llm = null } = {}) {
    fields(document, ["text"], PREVIEW_OPTIONAL);
    await store.projectResponse(this.wasm, this.tree, projectId);
    const draftId = await this.preparationAccount(projectId, document.draft_id);
    const text = document.text;
    if (typeof text !== "string") throw refused("scenario text must be a string");
    let request = null;
    // The builder reads the request as Python's builder does: the form's as posted (a field left
    // out keeps the model's default, `duration_days` 7, an int), the text parser's dump otherwise.
    let posted = false;
    let inputSha256;
    let extractionSource;
    let parseWarnings = [];
    let missingFields = [];
    let llmUsage = { mode: "offline", api_request_count: 0, spent_usd: new PyFloat(0) };
    let relayNotes = [];
    // A request as the core read it: `{request: RawJson, input_sha256}`.
    const formRequest = () => {
      let text;
      try {
        text = this.wasm.scenarioRequest(encoder.encode(JSON.stringify(document.request)));
      } catch (error) {
        throw coreError(error, "条件の入力の項目");
      }
      return { request: new RawJson(rawMember(text, "request")), input_sha256: JSON.parse(text).input_sha256 };
    };
    if (pyStrip(text)) {
      let parsedText;
      try {
        if (llm) {
          const read = await this.readWithLlm(text, llm);
          if (read.failure) {
            await this.recordCall(projectId, draftId, read.call);
            throw read.failure;
          }
          parsedText = read.parsedText;
          llmUsage = read.usage;
          if (read.note) relayNotes = [read.note];
          await this.recordCall(projectId, draftId, read.call);
        } else {
          parsedText = this.wasm.parseScenarioText(text);
        }
      } catch (error) {
        throw coreError(error, "文の読み取り");
      }
      const parsed = JSON.parse(parsedText);
      posted = truthy(document.request);
      request = posted ? formRequest().request : parsed.request === null ? null : new RawJson(rawMember(parsedText, "request"));
      inputSha256 = parsed.input_sha256;
      extractionSource = parsed.source;
      parseWarnings = parsed.warnings;
      missingFields = parsed.missing_fields;
    } else if (truthy(document.request)) {
      const read = formRequest();
      posted = true;
      request = read.request;
      inputSha256 = read.input_sha256;
      extractionSource = "structured_form";
    } else {
      return answerJson({ can_start: false, missing_fields: ["municipality", "disaster", "evacuees"], warnings: [], draft_id: draftId });
    }
    if (request === null) return answerJson({ can_start: false, missing_fields: missingFields, warnings: [...relayNotes, ...parseWarnings], draft_id: draftId });
    for (const name of PREVIEW_OPTIONAL) {
      if (!["request", "draft_id", "selected_shelter_id"].includes(name) && document[name] !== undefined && document[name] !== null && !(name === "estat_category_codes" && !truthy(document[name]))) {
        throw unsupported(name);
      }
    }
    const index = this.shelterIndex ? await this.shelterIndex() : null;
    if (!index) throw unsupported("GSIの避難所一覧の索引がないサイト");
    const selected = document.selected_shelter_id ?? null;
    if (selected !== null && (typeof selected !== "string" || !/^(GSI|MUNI)-[A-Za-z0-9._:-]{1,64}$/.test(selected))) {
      throw refused("invalid selected shelter identifier");
    }
    const regionalRequest = researchRequest(JSON.parse(request.text));
    const fold = (value) => this.wasm.casefold(value);
    const supplement = this.regionData
      ? this.regionData(regionalRequest, index, fold).then((data) => ({ data }), () => ({ error: true }))
      : Promise.resolve({});
    let researched;
    try {
      const result = await research({
        request: regionalRequest, now: this.now(), index,
        shelterRows: this.shelterRows, casefold: fold, staticLookup: this.staticLookup,
        ...(this.fetchJson ? { fetchJson: this.fetchJson } : {}),
      });
      const { data, error } = await supplement;
      const complete = this.nationalRegion && index.national_data
        ? await this.nationalRegion(result.document, data, selected, index.national_data, hazardKinds(regionalRequest.disaster))
        : data;
      researched = integrateOpenData(result, complete, selected, error);
    } catch (error) {
      if (error instanceof BrowserUnsupported) throw unsupported(error.message);
      throw error;
    }
    if (!researched) throw refused("選択した指定避難所をこの地域の出典から確認できません。");
    const requestText = request.text;
    let built;
    try {
      const asBuilt = posted ? JSON.stringify(document.request) : requestText;
      built = this.wasm.buildScenario(encoder.encode(asBuilt), encoder.encode(researched.text), inputSha256, extractionSource);
    } catch (error) {
      throw coreError(error, "シナリオの組み立て");
    }
    let scenarioText;
    let designText;
    let approvalBlockers;
    let builderWarnings;
    let approvedHash;
    let canStart;
    let geometryHash;
    try {
      ({ approvedHash, canStart, geometryHash } = built);
      scenarioText = decoder.decode(built.scenario()).trimEnd();
      designText = decoder.decode(built.facilityDesign()).trimEnd();
      approvalBlockers = JSON.parse(built.approvalBlockers());
      builderWarnings = JSON.parse(built.warnings());
    } finally {
      built.free();
    }
    // The draft keeps the research without the shelters' addresses (workspace.py's
    // `research_record`); the answer has them.
    const draftResearch = pyJson({ ...researched.document, shelters: researched.document.shelters.map(({ address, ...shelter }) => shelter) });
    const previewId = this.newId();
    const content = {
      usage_account_id: draftId,
      kind: "scenario",
      project_id: projectId,
      scenario: new RawJson(scenarioText),
      can_start: canStart,
      hash: approvedHash,
      approval_blockers: approvalBlockers,
      facility_design: new RawJson(designText),
      request: new RawJson(requestText),
      research: new RawJson(draftResearch),
    };
    await this.saveDraft(projectId, previewId, "scenario", answerJson(content));
    return answerJson({
      scenario: new RawJson(scenarioText),
      approved_hash: approvedHash,
      can_start: canStart,
      approval_blockers: approvalBlockers,
      warnings: [...relayNotes, ...parseWarnings, ...builderWarnings],
      research: new RawJson(researched.text),
      request: new RawJson(requestText),
      llm_usage: llmUsage,
      draft_id: draftId,
      facility_design: new RawJson(designText),
      geometry_hash: geometryHash,
      preview_id: previewId,
    });
  }

  // ---- POST {project}/scenario-approve ----

  async approve(projectId, document) {
    fields(document, ["preview_id", "approved_hash", "approved", "run_id"]);
    const { contentText } = await this.draft(projectId, document.preview_id);
    const preview = JSON.parse(contentText);
    if (preview.project_id !== projectId) throw refused("draft belongs to another Project");
    if (preview.kind !== "scenario") throw refused("preview expired; generate and review a new preview");
    if (document.approved !== true || document.approved_hash !== preview.hash || !preview.can_start) {
      throw refused("approval must match a startable reviewed scenario");
    }
    if (typeof document.run_id !== "string" || !ID.test(document.run_id)) throw refused("invalid artifact identifier");
    const existing = await this.tree.read([projectId, "runs", document.run_id, "run.json"]);
    let scenarioId;
    let scenarioVersion;
    if (existing !== null) {
      const run = JSON.parse(decoder.decode(existing));
      if (run.scenario_hash !== preview.hash) throw refused("run_id_conflict");
      scenarioId = run.scenario_id;
      scenarioVersion = run.scenario_version;
    } else {
      const scenarioBytes = encoder.encode(rawMember(contentText, "scenario"));
      const saved = await store.saveScenario(this.tree, projectId, { scenarioBytes, scenarioHash: preview.hash });
      scenarioId = saved.scenario_id;
      scenarioVersion = saved.scenario_version;
    }
    const answer = await this.runs(projectId, { run_id: document.run_id, scenario_id: scenarioId, scenario_version: scenarioVersion, usage_account_id: preview.usage_account_id });
    await this.bindPreparation(projectId, preview.usage_account_id, document.run_id);
    return answer;
  }

  // ---- POST {project}/runs ----

  async runs(projectId, document) {
    fields(document, ["run_id", "scenario_id", "scenario_version"], ["usage_account_id", "execution_mode"]);
    if ("execution_mode" in document && document.execution_mode !== "offline") throw refused("only_explicit_offline_experiment_mode_is_supported");
    const runId = document.run_id;
    if (typeof runId !== "string" || !ID.test(runId)) throw refused("invalid artifact identifier");
    const existing = await this.tree.read([projectId, "runs", runId, "run.json"]);
    if (existing !== null) {
      const run = JSON.parse(decoder.decode(existing));
      if (run.scenario_id !== document.scenario_id || run.scenario_version !== document.scenario_version) throw refused("run_id_conflict");
      if ((await store.branches(this.tree, projectId, runId)).length > 0) return store.runResponse(this.wasm, this.tree, projectId, runId);
    }
    const scenarioBytes = await this.tree.read([projectId, "scenarios", document.scenario_id, `v${document.scenario_version}.scenario.json`]);
    if (scenarioBytes === null) throw refused("saved artifact is missing or corrupt");
    let entry;
    let modelVersions;
    let evidence;
    try {
      entry = this.wasm.initialEntry(scenarioBytes);
      modelVersions = JSON.parse(this.wasm.modelVersions(scenarioBytes));
      evidence = this.wasm.runEvidence(scenarioBytes);
    } catch (error) {
      throw coreError(error, "このシナリオの0分の世界");
    }
    const seed = JSON.parse(decoder.decode(scenarioBytes)).seed;
    await store.createRun(this.tree, projectId, {
      runId,
      scenarioId: document.scenario_id,
      scenarioVersion: document.scenario_version,
      seed,
      modelVersions,
      evidenceBytes: evidence,
      createdAt: store.createdAtOf(this.now()),
    });
    // The branch `main` at minute 0 of the world (the core's `Procedure.start`): its stored Run's
    // "run" line and "export" piece, and its record there without a status.
    const procedure = this.wasm.Procedure.start(projectId, runId, "main", entry, undefined, SAVE_EVERY);
    try {
      await store.stepHost(this.wasm, this.tree).finish(procedure);
    } finally {
      procedure.free();
    }
    return store.runResponse(this.wasm, this.tree, projectId, runId);
  }
}
