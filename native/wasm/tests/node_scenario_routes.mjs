// The Scenario screen's routes in the browser against the Python server (Issue #301).
//
// Usage: node native/wasm/tests/node_scenario_routes.mjs PKG_DIR [CASE ...]
//   PKG_DIR: the output of `wasm-bindgen --target nodejs` for sheltersim_wasm.wasm.
//
// For each case of native/core/tests/data/scenario_corpus.json (#293), js/scenario_routes.mjs
// answers `scenario-preview` with the corpus's body, clock and public services (the recorded
// address search and shelter CSV of native/core/tests/data/research_cases.json, the CSV's index and
// rows by municipality code), in a memory store. The answer must be the server's: its status and
// error, or its fields (but `draft_id` and `preview_id`, uuid4 in both), the Scenario's and the
// FacilityDesign's bytes (sha256) and the research; the draft keeps the research without the
// shelters' addresses, as the server's does. A case that can start is then approved: the Run's
// `model_versions`, its evidence and its world at minute 0 must be the server's (sha256).

import { readFileSync } from "node:fs";
import { createRequire } from "node:module";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import assert from "node:assert/strict";

const pkg = process.argv[2];
if (!pkg) {
  console.error("usage: node node_scenario_routes.mjs PKG_DIR [CASE ...]");
  process.exit(2);
}
const only = new Set(process.argv.slice(3));
const require = createRequire(import.meta.url);
const wasm = require(join(resolve(pkg), "sheltersim_wasm.js"));
const here = dirname(fileURLToPath(import.meta.url));
const data = join(here, "..", "..", "core", "tests", "data");
const corpus = JSON.parse(readFileSync(join(data, "scenario_corpus.json"), "utf8"));
const recorded = JSON.parse(readFileSync(join(data, "research_cases.json"), "utf8"));
const { ScenarioRoutes } = await import(join(here, "..", "js", "scenario_routes.mjs"));
const store = await import(join(here, "..", "js", "project_store.mjs"));
const research = await import(join(here, "..", "js", "research.mjs"));
const { errorAnswer } = await import(join(here, "..", "js", "api_answers.mjs"));

const encoder = new TextEncoder();
const sha = (bytes) => wasm.sha256Hex(typeof bytes === "string" ? encoder.encode(bytes) : bytes);
async function fakeFetch(url) {
  const query = new URL(url).searchParams.get("q");
  const answer = Object.hasOwn(recorded.address, query) ? recorded.address[query] : { status: 200, body: "[]" };
  if (answer === null) throw new TypeError("fetch failed");
  const bytes = encoder.encode(answer.body);
  return { status: answer.status, arrayBuffer: async () => bytes.buffer };
}
let ids = 0;
const routesOf = (tree) =>
  new ScenarioRoutes({
    wasm,
    tree,
    shelterIndex: async () => recorded.indexes.corpus,
    shelterRows: async (code) => recorded.rows.corpus[code],
    fetchJson: (url) => research.gsiFetchJson(url, fakeFetch),
    now: () => new Date(corpus.now),
    newId: () => `${(ids += 1).toString(16).padStart(32, "0")}`,
  });

async function answered(task) {
  try {
    return { status: 200, body: JSON.parse(await task()) };
  } catch (error) {
    const { status, body } = errorAnswer(error);
    return { status, body: JSON.parse(body), error };
  }
}

// The cases the browser answers browser_unsupported: none since the site holds the shelter rows
// a municipality code's lookup reads (#332).
const UNSUPPORTED = new Set();

let failures = 0;
let compared = 0;
let refused = 0;
let runs = 0;
for (const [name, item] of Object.entries(corpus.cases)) {
  if (only.size > 0 && !only.has(name)) continue;
  const tree = store.memoryTree();
  await store.createProject(tree, "corpus");
  const routes = routesOf(tree);
  const problems = [];
  const preview = await answered(() => routes.preview("corpus", item.body));
  if (UNSUPPORTED.has(name)) {
    if (preview.status !== 409 || preview.body.code !== "browser_unsupported") problems.push(`not refused: ${preview.status}`);
    else refused += 1;
  } else if (preview.status !== item.status) {
    problems.push(`status ${preview.status} (${JSON.stringify(preview.body).slice(0, 200)}), not ${item.status}`);
    if (preview.error && preview.status >= 500) problems.push(preview.error.stack);
  } else if (item.status !== 200) {
    for (const key of Object.keys(item.answer)) {
      if (JSON.stringify(preview.body[key]) !== JSON.stringify(item.answer[key])) problems.push(`${key}: ${JSON.stringify(preview.body[key])} != ${JSON.stringify(item.answer[key])}`);
    }
  } else {
    const body = preview.body;
    for (const key of Object.keys(item.answer)) {
      let mine = body[key];
      let theirs = item.answer[key];
      if (key === "request") {
        const sorted = (value) => ({ ...value, field_origins: Object.fromEntries(Object.entries(value.field_origins).sort()) });
        mine = sorted(mine);
        theirs = sorted(theirs);
      }
      try {
        assert.deepEqual(mine, theirs);
      } catch {
        problems.push(`${key}: ${JSON.stringify(mine).slice(0, 300)} != ${JSON.stringify(theirs).slice(0, 300)}`);
      }
    }
    const extra = Object.keys(body).filter((key) => !(key in item.answer) && !["scenario", "research", "facility_design", "draft_id", "preview_id"].includes(key));
    if (extra.length > 0) problems.push(`more keys: ${extra}`);
    if (item.scenario) {
      // The answer's own bytes of the Scenario and the FacilityDesign, as the routes wrote them.
      const draft = await routes.draft("corpus", body.preview_id);
      const content = draft.contentText;
      const scenarioText = content.slice(content.indexOf('"scenario":') + 11, content.lastIndexOf(',"usage_account_id":'));
      if (sha(scenarioText) !== item.scenario.sha256) problems.push(`the Scenario differs (${scenarioText.length} bytes, not ${item.scenario.length})`);
      const designText = content.slice(content.indexOf('"facility_design":') + 18, content.indexOf(',"hash":'));
      if (sha(designText) !== item.facility_design.sha256) problems.push("the FacilityDesign differs");
      try {
        assert.deepEqual(body.research, corpus.research[item.research]);
      } catch {
        problems.push("the research differs");
      }
      const kept = JSON.parse(content).research;
      const withoutAddresses = { ...corpus.research[item.research], shelters: corpus.research[item.research].shelters.map(({ address, ...shelter }) => shelter) };
      try {
        assert.deepEqual(kept, withoutAddresses);
      } catch {
        problems.push("the draft's research differs");
      }
    }
    if (item.run && problems.length === 0) {
      const run = await answered(() => routes.approve("corpus", { preview_id: body.preview_id, approved_hash: body.approved_hash, approved: true, run_id: "run-corpus" }));
      if (run.status !== 200) {
        problems.push(`approve: ${run.status} ${JSON.stringify(run.body)}`);
      } else {
        const versions = { ...corpus.common.model_versions, ...item.run.model_versions };
        try {
          assert.deepEqual(run.body.model_versions, versions);
        } catch {
          problems.push("model_versions differ");
        }
        const evidence = await tree.read(["corpus", "runs", "run-corpus", "evidence.json"]);
        if (sha(evidence) !== item.run.evidence.sha256) problems.push("the evidence differs");
        const scenarioBytes = await store.runScenarioBytes(tree, "corpus", "run-corpus");
        if (sha(wasm.initialEntry(scenarioBytes)) !== item.run.export.sha256) problems.push("the world at minute 0 differs");
        if (run.body.branches.length !== 1 || run.body.branches[0].computed_until !== 0) problems.push(`branches ${JSON.stringify(run.body.branches)}`);
        runs += 1;
      }
    }
  }
  compared += 1;
  if (problems.length > 0) {
    failures += 1;
    console.log(`${name}: FAILED`);
    for (const problem of problems) console.log(`  ${problem}`);
  }
}
if (failures > 0) {
  console.error(`${failures} of ${compared} cases differ`);
  process.exit(1);
}
console.log(`scenario routes: ok (${compared} cases, ${runs} Runs, ${refused} refused as unsupported)`);

if (only.size === 0 || only.has("regional")) {
  const { regionalLoader } = await import(join(here, "..", "js", "open_data.mjs"));
  const tree = store.memoryTree();
  await store.createProject(tree, "regional");
  const gsi = recorded.indexes.corpus;
  const code = "13107";
  const id = "GSI-E1310700001111";
  const version = "a".repeat(64);
  const source = { id: "TEST-PUBLISHED", title: "Synthetic test", source_kind: "official", scenario: "Synthetic test scenario" };
  const document = {
    schema_version: 1, version, shelter_sha256: gsi.sha256,
    municipality_code: code, name: "東京都墨田区", retrieved_at: corpus.now,
    sources: { [source.id]: source },
    population: {
      age_bands: [{ label: "65～69歳", age_min: 65, age_max: 69, population_count: 100, source_ids: [source.id] }],
      household_mix: { size_weights: { 1: 100 }, source_ids: [source.id] },
    },
    facilities: {
      [id]: {
        id, latitude: 35.71, longitude: 139.8, values_source_id: source.id,
        values: { capacity: 50, gross_area_m2: 500, usable_sleeping_area_m2: 350, accessible_toilet_count: 3, water_station_count: 3, water_ml: 8700, food_meal_units: 63 },
      },
    },
    emergency_register: { source_id: source.id, count: 1 },
    emergency_places: [{ id: "GSI-E1310700002201", name: "Emergency playground", latitude: 35.72, longitude: 139.8, source_id: source.id }],
    hazards: {
      flood: [{ facility_id: id, source_id: source.id, kind: "flood", categories: ["C1"], status: "intersects" }],
      tsunami: [{ facility_id: id, source_id: source.id, kind: "tsunami", categories: [], status: "no_intersection" }],
      inland_flood: [{ facility_id: id, source_id: source.id, kind: "inland_flood", categories: [], status: "outside_coverage" }],
      storm_surge: [{ facility_id: id, source_id: source.id, kind: "storm_surge", categories: ["C2"], status: "boundary" }],
      landslide: [{ facility_id: id, source_id: source.id, kind: "landslide", categories: [], status: "coverage_unknown" }],
    },
    elevation: { [id]: { metres: 4.5, source_id: source.id, resolution: "test" } },
  };
  const downloads = [];
  const baseRoutes = routesOf(tree);
  const routes = routesOf(tree);
  routes.staticLookup = true;
  routes.fetchJson = () => { throw Error("static preview made an external address request"); };
  routes.regionData = regionalLoader(async (path) => {
    downloads.push(path);
    if (path === "index.json") return { schema_version: 1, regions: { [code]: { name: document.name, version, hazards: Object.keys(document.hazards) } } };
    const prefix = `${code}-${version}`;
    if (path === `${prefix}.json`) return document;
    const kind = path.slice(prefix.length + 1, -5);
    assert.ok(Object.hasOwn(document.hazards, kind));
    return { schema_version: 1, municipality_code: code, version, kind, rows: document.hazards[kind] };
  });
  const input = {
    text: "", selected_shelter_id: id,
    request: { municipality: document.name, disaster: "洪水", evacuees: 4, duration_days: 1 },
  };
  const first = performance.now();
  const preview = JSON.parse(await routes.preview("regional", input));
  const cold = performance.now() - first;
  assert.equal(preview.research.open_data.version, version);
  assert.deepEqual(preview.research.open_data.hazards.map((hazard) => hazard.kind), ["flood", "inland_flood"]);
  assert.equal(preview.research.open_data.elevation[id].metres, 4.5);
  assert.equal(preview.facility_design.capacity_supported, 50);
  assert.equal(preview.scenario.initial_stock.water_ml, 8700);
  assert.equal(preview.scenario.facilities.filter((facility) => facility.kind === "water_station").length, 3);
  assert.equal(preview.scenario.initial_stock.food_meal_units, 63);
  assert.deepEqual(preview.scenario.initial_stock.source_ids, [source.id]);
  assert.equal(preview.scenario.facilities.filter((facility) => facility.id.startsWith("accessible_toilet_")).length, 3);
  assert.equal(preview.scenario.provenance.population_generation.age_bands[0].population_count, 100);
  assert.deepEqual(preview.scenario.provenance.population_generation.household_mix.size_weights, { 1: 100 });
  const people = Object.values(preview.scenario.model_configs.population.people);
  assert.equal(people.length, 4);
  assert.ok(people.every((person) => person.age_years >= 65 && person.age_years <= 69));
  assert.equal(new Set(people.map((person) => person.household_id)).size, 4);
  assert.equal(preview.can_start, true, JSON.stringify(preview.approval_blockers));
  await routes.approve("regional", {
    preview_id: preview.preview_id, approved_hash: preview.approved_hash, approved: true, run_id: "run-regional",
  });
  const scenarioBytes = await store.runScenarioBytes(tree, "regional", "run-regional");
  const saved = JSON.parse(new TextDecoder().decode(scenarioBytes));
  assert.equal(saved.provenance.region_research.open_data.selected_shelter_id, id);
  assert.equal(saved.initial_stock.water_ml, 8700);
  const simulation = new wasm.Simulation(wasm.initialEntry(scenarioBytes));
  try {
    assert.equal(simulation.advance(60), 60);
    assert.equal(simulation.minute(), 60);
    assert.ok(simulation.saved_point().length);
  } finally {
    simulation.free();
  }
  const warm = [];
  const baseline = [];
  for (let attempt = 0; attempt < 7; attempt += 1) {
    const bench = performance.now();
    await baseRoutes.preview("regional", { text: "", request: input.request });
    baseline.push(performance.now() - bench);
    const start = performance.now();
    const repeated = JSON.parse(await routes.preview("regional", input));
    assert.equal(repeated.approved_hash, preview.approved_hash);
    warm.push(performance.now() - start);
  }
  assert.equal(downloads.length, 4, "one index, one regional snapshot and only the applicable flood and inland layers");
  const explicit = JSON.parse(await routes.preview("regional", {
    ...input, request: { ...input.request, accessible_toilet_count: 1, field_origins: { accessible_toilet_count: "user" } },
  }));
  assert.equal(explicit.scenario.facilities.filter((facility) => facility.id.startsWith("accessible_toilet_")).length, 1);
  const crowded = JSON.parse(await routes.preview("regional", {
    ...input, request: { ...input.request, evacuees: 55 },
  }));
  assert.equal(crowded.can_start, false);
  assert.equal(crowded.facility_design.capacity_supported, 50);
  assert.equal(Object.keys(crowded.scenario.model_configs.population.people).length, 55);
  const other = JSON.parse(await routes.preview("regional", { ...input, request: { ...input.request, disaster: "津波" } }));
  assert.deepEqual(other.research.open_data.hazards.map((hazard) => hazard.kind), ["tsunami"]);
  const typhoon = JSON.parse(await routes.preview("regional", { ...input, request: { ...input.request, disaster: "台風" } }));
  assert.deepEqual(typhoon.research.open_data.hazards.map(entry => entry.kind), ["flood", "inland_flood", "storm_surge", "landslide"]);
  assert.equal(typhoon.research.emergency_places[0].latitude, 35.72);
  const wrong = await answered(() => routes.preview("regional", { ...input, selected_shelter_id: "GSI-E9999900001111" }));
  assert.equal(wrong.status, 409);
  // Only the selected facility contributes point evidence or operating conditions.
  const synthetic = JSON.parse(await routes.preview("regional", { ...input, selected_shelter_id: null }));
  assert.deepEqual(synthetic.research.open_data.hazards, []);
  assert.deepEqual(synthetic.research.open_data.elevation, {});
  assert.deepEqual(synthetic.research.open_data.facility_values, {});
  assert.equal(synthetic.scenario.provenance.population_generation.age_bands[0].population_count, 100);

  const waterId = preview.scenario.facilities.find((item) => item.kind === "water_station").id;
  const mealId = preview.scenario.facilities.find((item) => item.kind === "meal_distribution").id;
  const scheduled = JSON.parse(await routes.preview("regional", {
    ...input, request: { ...input.request, operational_conditions: { scheduled: [
      { kind: "facility_outage", facility_id: "toilet_01", start_minute: 10, end_minute: 20, units_out: 1 },
      { kind: "water_outage", facility_id: waterId, start_minute: 25, end_minute: 35 },
      { kind: "power_outage", facility_id: mealId, start_minute: 40, end_minute: 50 },
    ] } },
  }));
  assert.equal(scheduled.can_start, true, JSON.stringify(scheduled.approval_blockers));
  await routes.approve("regional", { preview_id: scheduled.preview_id, approved_hash: scheduled.approved_hash, approved: true, run_id: "outages" });
  const outageScenario = await store.runScenarioBytes(tree, "regional", "outages");
  const outageSimulation = new wasm.Simulation(wasm.initialEntry(outageScenario));
  try {
    const frameAt = (minute) => {
      const ticks = minute - outageSimulation.minute();
      if (ticks) assert.equal(outageSimulation.advance(ticks), ticks);
      return JSON.parse(new TextDecoder().decode(outageSimulation.frame("outages", "main", minute)));
    };
    const initial = frameAt(0);
    assert.equal(initial.operational_demand.resources.water_ml, 8700);
    assert.equal(initial.operational_demand.resources.food_meal_units, 63);
    const down = frameAt(11);
    const restored = frameAt(21);
    const waterDown = frameAt(26);
    const waterRestored = frameAt(36);
    const powerDown = frameAt(41);
    const powerRestored = frameAt(51);
    const facility = (frame, key) => frame.facilities.find((record) => record.id === key);
    assert.equal(facility(initial, "toilet_01").working_units, 1);
    assert.equal(facility(down, "toilet_01").working_units, 0);
    assert.equal(facility(restored, "toilet_01").working_units, 1);
    const applied = (frame, type, minute) =>
      frame.events.some((event) => event.event_type === type && event.minute === minute && event.status === "applied");
    assert.ok(applied(waterDown, "water_outage", 25));
    assert.ok(applied(waterRestored, "water_restored", 35));
    assert.ok(applied(powerDown, "power_outage", 40));
    assert.ok(applied(powerRestored, "power_restored", 50));
    assert.equal(facility(powerDown, mealId).working_units, 0);
    assert.equal(facility(powerRestored, mealId).working_units, 1);
  } finally {
    outageSimulation.free();
  }
  const zone = JSON.parse(await routes.preview("regional", {
    ...input, request: { ...input.request, operational_conditions: { scheduled: [
      { kind: "zone_closure", zone_id: "toilet", start_minute: 12, end_minute: 22 },
      { kind: "zone_closure", zone_id: "sleeping", start_minute: 24, end_minute: 30 },
    ] } },
  }));
  assert.equal(zone.can_start, true, JSON.stringify(zone.approval_blockers));
  await routes.approve("regional", { preview_id: zone.preview_id, approved_hash: zone.approved_hash, approved: true, run_id: "zone-closure" });
  const zoneBytes = await store.runScenarioBytes(tree, "regional", "zone-closure");
  const zoneRun = new wasm.Simulation(wasm.initialEntry(zoneBytes));
  try {
    const frame = () => JSON.parse(new TextDecoder().decode(zoneRun.frame("zone-closure", "main", zoneRun.minute())));
    zoneRun.advance(13);
    const closed = frame();
    assert.ok(closed.events.some(event => event.event_type === "effect_program_geometry" && event.minute === 12 && event.status === "applied"));
    assert.equal(closed.facilities.find(facility => facility.id === "toilet_01").working_units, 0);
    const entry = closed.geometry_overlay.route_modifiers.route_corridor_toilet;
    assert.equal(Object.values(entry.modifiers)[0].accessible, false);
    assert.equal(closed.geometry_overlay.route_modifiers.route_toilet_corridor, undefined);
    zoneRun.advance(10);
    const reopened = frame();
    assert.ok(reopened.events.some(event => event.event_type === "effect_program_geometry_expire" && event.minute === 22 && event.status === "applied"));
    assert.equal(reopened.facilities.find(facility => facility.id === "toilet_01").working_units, 1);
    assert.equal(reopened.geometry_overlay.route_modifiers.route_corridor_toilet, undefined);
    zoneRun.advance(2);
    assert.ok(frame().geometry_overlay.route_modifiers.route_corridor_sleeping);
    zoneRun.advance(6);
    assert.equal(frame().geometry_overlay.route_modifiers.route_corridor_sleeping, undefined);
  } finally {
    zoneRun.free();
  }
  const median = (values) => values.sort((a, b) => a - b)[Math.floor(values.length / 2)].toFixed(1);
  console.log(`regional preview: ok (baseline median ${median(baseline)} ms, first regional ${cold.toFixed(1)} ms, repeated regional median ${median(warm)} ms, ${downloads.length} asset reads)`);
}
