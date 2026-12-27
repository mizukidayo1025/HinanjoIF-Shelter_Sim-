/* The scenario page: the conditions (and, with the API on, a text), their preview and approval. */
(() => {
  "use strict";
  const app = window.HinanjoApp;
  const {
    ownProject, state, $, json, llmModeLabel, disasterName, num, el, ownBase, api, ensureProject,
    show, controls, drawMap, drawPopulation,
  } = app;
  const {
    stopPlayback, clearRunView, refreshRuns, refreshRun, invalidateIntervention, resetChat,
  } = app.later;
  let regionalChoice = null;
  function newScenario() {
    regionalChoice = null;
    clearOutages();
    clearTimeout(state.poll);
    stopPlayback();
    state.scope++;
    state.project = ownProject();
    state.run = null;
    state.branch = "main";
    state.data = null;
    state.frame = null;
    state.loadedRun = null;
    state.comparison = null;
    state.history = [];
    state.context = null;
    state.report = null;
    state.summary = null;
    invalidateIntervention();
    resetChat();
    clearRunView();
    show("scenario");
    void refreshRuns().catch(() => {
      /* The Project is made on the first preview. */
    });
  }
  function invalidateScenario() {
    state.inputVersion++;
    if (regionalChoice && regionalChoice.name !== $("municipality").value.trim()) {
      regionalChoice = null;
      clearOutages();
    }
    state.preview = null;
    $("scenario-check").checked = false;
    $("scenario-check").disabled = true;
    $("approve").disabled = true;
    $("preview-result").hidden = true;
    $("preview-empty").hidden = false;
    $("preview-step").classList.remove("current");
    $("blockers").replaceChildren(
      el("p", "入力が変更されました。再プレビューしてください。", "muted"),
    );
  }
  const outageForm = $("scenario-outages");
  outageForm.hidden = !window.HinanjoBrowserApi;
  let outageFacilities = [];
  let outageZones = [];
  const scheduledOutages = [];
  function refreshOutageTargets() {
    const kind = $("scenario-outage-kind").value;
    const target = $("scenario-outage-target");
    const selected = target.value;
    const eligible = kind === "zone_closure" ? outageZones : outageFacilities.filter((item) => kind && (kind !== "water_outage" || item.kind === "water_station"));
    target.replaceChildren(new Option("プレビューした設備・区画を選択", ""), ...eligible.map((item) => new Option(item.name ?? item.id, item.id)));
    if (eligible.some((item) => item.id === selected)) target.value = selected;
    $("scenario-outage-kind").disabled = scheduledOutages.length >= 32;
    $("scenario-outage-add").disabled = !kind;
    for (const id of ["scenario-outage-target", "scenario-outage-start", "scenario-outage-end"]) {
      $(id).disabled = !kind;
      $(id).required = Boolean(kind);
    }
  }
  function outageDraft() {
    const kind = $("scenario-outage-kind").value;
    const target = $("scenario-outage-target").value;
    const start = $("scenario-outage-start").value;
    const end = $("scenario-outage-end").value;
    return {
      request: {
        kind,
        [kind === "zone_closure" ? "zone_id" : "facility_id"]: target,
        start_minute: Number(start),
        end_minute: Number(end),
        ...(kind === "facility_outage" ? { units_out: 1 } : {}),
      },
      kindLabel: $("scenario-outage-kind").selectedOptions[0]?.textContent,
      targetLabel: $("scenario-outage-target").selectedOptions[0]?.textContent,
    };
  }
  function renderOutages() {
    $("scenario-outage-list").replaceChildren(...scheduledOutages.map((outage, index) => {
      const row = el("li", `${outage.kindLabel} ／ ${outage.targetLabel} ／ ${outage.request.start_minute}–${outage.request.end_minute}分 `);
      const remove = el("button", "削除");
      remove.type = "button";
      remove.addEventListener("click", () => {
        scheduledOutages.splice(index, 1);
        renderOutages();
        refreshOutageTargets();
        invalidateScenario();
      });
      row.append(remove);
      return row;
    }));
  }
  function clearOutages() {
    scheduledOutages.length = 0;
    outageFacilities = [];
    outageZones = [];
    $("scenario-outage-kind").value = "";
    renderOutages();
    refreshOutageTargets();
  }
  $("scenario-outage-add").addEventListener("click", () => {
    const fields = ["scenario-outage-target", "scenario-outage-start", "scenario-outage-end"];
    if (!fields.every((id) => $(id).reportValidity())) return;
    scheduledOutages.push(outageDraft());
    $("scenario-outage-kind").value = "";
    renderOutages();
    refreshOutageTargets();
    invalidateScenario();
  });
  $("scenario-outage-kind").addEventListener("change", refreshOutageTargets);
  refreshOutageTargets();
  function scenarioRequest() {
    const req = {},
      origins = {};
    for (const [id, key, type] of [
      ["municipality", "municipality", "string"],
      ["disaster", "disaster", "string"],
      ["evacuees", "evacuees", "number"],
      ["duration", "duration_days", "number"],
      ["staff-count", "staff_count", "number"],
      ["area", "gross_area_m2", "number"],
      ["toilets", "accessible_toilet_count", "number"],
    ]) {
      const value = $(id).value.trim();
      if (value !== "") {
        req[key] = type === "number" ? Number(value) : value;
        origins[key] = "user";
      }
    }
    if ($("facility-type").value) {
      req.facility_conditions = [
        `施設種別（利用者入力）: ${$("facility-type").value}`,
      ];
      origins.facility_conditions = "user";
    }
    if ($("food").value !== "" || $("water").value !== "") {
      req.operational_conditions = {
        initial_resources: {
          status:
            $("food").value !== "" && $("water").value !== ""
              ? "entered"
              : "incomplete",
          food_meal_units:
            $("food").value === "" ? null : Number($("food").value),
          water_ml:
            $("water").value === ""
              ? null
              : Math.round(Number($("water").value) * 1000),
          source_kind: "operator",
        },
      };
      origins.operational_conditions = "user";
    }
    if (!outageForm.hidden) {
      const scheduled = scheduledOutages.map((outage) => outage.request);
      if ($("scenario-outage-kind").value) scheduled.push(outageDraft().request);
      if (scheduled.length) {
        req.operational_conditions ??= {};
        req.operational_conditions.scheduled = scheduled;
        origins.operational_conditions = "user";
      }
    }
    req.field_origins = origins;
    return req;
  }
  // The conditions are the form's: 自治体・災害種別・避難者数 are required there (#583). A text
  // is read only with the API on, by the AI (its fieldset is disabled while off, and its value
  // is then not sent at all): the text with the form's basic conditions is read first, and its
  // request completed by the form's fields, which win.
  async function previewScenario(selection, municipalityCode = null) {
    if (!$("scenario-form").reportValidity()) return;
    const version = state.inputVersion;
    const sequence = state.previewSequence = (state.previewSequence ?? 0) + 1;
    const current = () => version === state.inputVersion && sequence === state.previewSequence;
    let req = scenarioRequest();
    if (selection === undefined && regionalChoice?.name === req.municipality) {
      selection = regionalChoice.id;
      municipalityCode ??= regionalChoice.code;
    }
    if (municipalityCode) req.municipality_code = municipalityCode;
    const text = state.llm?.on === true ? $("scenario-text").value.trim() : "";
    await ensureProject(ownProject());
    if (text) {
      const hints = [
        `${req.municipality}で`,
        req.disaster,
        `${req.evacuees}人`,
        req.duration_days ? `${req.duration_days}日間` : null,
      ]
        .filter(Boolean)
        .join("、");
      const extracted = await api(`${ownBase()}/scenario-preview`, {
        text: `${text}\n入力欄の指定: ${hints}`,
      });
      if (!current()) return;
      if (!extracted.request)
        throw new Error(
          `文章を読み取れませんでした（不足項目：${(extracted.missing_fields || []).join("、")}）。`,
        );
      req = {
        ...extracted.request,
        ...req,
        field_origins: {
          ...extracted.request.field_origins,
          ...req.field_origins,
        },
      };
    }
    let result;
    try {
      result = await api(`${ownBase()}/scenario-preview`, {
        text, request: req, ...(selection ? { selected_shelter_id: selection } : {}),
      });
    } catch (error) {
      if (current()) throw error;
      return;
    }
    if (!current()) return;
    regionalChoice = {
      name: req.municipality, id: result.research?.open_data?.selected_shelter_id ?? null,
      code: result.research?.open_data?.municipality_code ?? result.research?.shelter_register?.resolved_municipality_code,
    };
    state.preview = result;
    renderPreview();
  }
  function sourceRows(box, rows) {
    box.replaceChildren();
    for (const row of rows || []) {
      const card = el("div", undefined, "source-row");
      card.append(el("strong", row.title || row.subject || row.id || "出典"));
      card.append(
        el(
          "span",
          `${row.source_kind || row.classification || "仮定・適用範囲は原文参照"} · ${row.reason || row.description || row.source_id || ""}`,
        ),
      );
      if (row.url) {
        try {
          const url = new URL(row.url);
          if (url.protocol === "https:" || url.protocol === "http:") {
            const a = el("a", " 出典を開く ↗");
            a.href = url.href;
            a.target = "_blank";
            a.rel = "noopener noreferrer";
            card.append(a);
          }
        } catch {
          /* Preserve as text only. */
        }
      }
      const metadata = [row.edition, row.geographic_scope, row.indicator, row.scenario, row.observed_on, row.retrieved_on, row.license_note].filter(Boolean);
      if (metadata.length) card.append(el("p", metadata.join(" ／ ")));
      if (row.value !== undefined) card.append(el("pre", json(row.value)));
      box.append(card);
    }
  }
  function renderMunicipalityCandidates(research) {
    const register = research?.shelter_register;
    const candidates = register?.municipality_candidates ?? [];
    const needsSelection = ["ambiguous_municipality", "unresolved_municipality"].includes(register?.status);
    $("municipality-resolution").hidden = !needsSelection || candidates.length === 0;
    $("preview-municipality-code").replaceChildren(...candidates.map((item) =>
      new Option(`${item.municipality_name}（${item.municipality_code}）`, item.municipality_code)));
  }
  $("municipality-refresh").addEventListener("click", async () => {
    const code = $("preview-municipality-code").value;
    const candidate = state.preview?.research?.shelter_register?.municipality_candidates
      ?.find((item) => item.municipality_code === code);
    if (!candidate) return;
    $("municipality").value = candidate.municipality_name;
    invalidateScenario();
    try {
      await previewScenario(null, code);
    } catch (error) {
      $("blockers").replaceChildren(el("p", error.message, "warning-item"));
    }
  });
  function renderPopulationMesh(rows, mesh) {
    if (!mesh?.cells?.some((cell) => cell.baseline != null || cell.projected != null)) return;
    const detail = el("details");
    const period = el("select");
    period.setAttribute("aria-label", "人口メッシュの時点");
    period.replaceChildren(new Option("2020年基準", "baseline"), new Option("2050年推計", "projected"));
    const grid = el("div", undefined, "regional-mesh-grid");
    grid.setAttribute("aria-label", "北が上の500 m人口メッシュ");
    const max = Math.max(1, ...mesh.cells.flatMap((cell) => [cell.baseline ?? 0, cell.projected ?? 0]));
    const draw = () => grid.replaceChildren(...mesh.cells.map((cell) => {
      const value = cell[period.value];
      const label = value == null ? "未確認" : num(value);
      const node = el("span", label);
      node.title = `${cell.code} ・ ${label}${value == null ? "" : "人"}`;
      if (cell.code === mesh.center) {
        node.classList.add("regional-mesh-selected");
        node.title = `選択施設 ・ ${node.title}`;
      }
      if (value != null) node.style.setProperty("--mesh-strength", `${10 + 65 * Math.sqrt(value / max)}%`);
      return node;
    }));
    period.addEventListener("change", draw);
    draw();
    detail.append(el("summary", "施設周辺の人口メッシュ"), period, grid,
      el("p", "500 mメッシュ、北が上、太枠が施設地点。2020年は国勢調査を基に配分した人口、2050年は将来推計。単位は人。両時点で同じ色基準を使用。"));
    rows.append(detail);
  }
  function renderRegionalPreview(preview) {
    const research = preview.research;
    renderMunicipalityCandidates(research);
    const data = research?.open_data;
    const shelters = research?.shelters?.filter((shelter) => shelter.designation_type === "designated_shelter") ?? [];
    const selected = data?.selected_shelter_id ?? preview.scenario?.provenance?.selected_shelter?.id ?? "";
    const current = shelters.find((shelter) => shelter.id === selected);
    const select = $("regional-shelter");
    const panel = $("regional-preview");
    panel.hidden = !data && shelters.length === 0;
    const names = new Map();
    for (const shelter of shelters) names.set(shelter.name, (names.get(shelter.name) ?? 0) + 1);
    select.replaceChildren(new Option("標準の合成施設", ""), ...shelters.map((item) => {
      const designation = item.emergency_place_ids?.length ? "（指定緊急避難場所を兼ねる）" : "";
      const address = names.get(item.name) > 1 ? `（${item.address ?? item.id}）` : "";
      return new Option(`${item.name}${designation}${address}`, item.id);
    }));
    outageFacilities = preview.scenario?.facilities ?? [];
    outageZones = (preview.scenario?.zones ?? []).filter((zone) => !["intake", "corridor"].includes(zone.id));
    refreshOutageTargets();
    select.value = selected;
    $("regional-refresh").disabled = true;
    const rows = $("regional-evidence");
    rows.replaceChildren();
    if (data?.age_bands || data?.household_mix) {
      const used = [data.age_bands && "年齢階級", data.household_mix && "世帯人数"].filter(Boolean);
      if (!data.age_bands) rows.append(el("p", "年齢構成にはモデルの既定値を使いました。"));
      if (!data.household_mix) rows.append(el("p", "世帯人数の構成にはモデルの既定値を使いました。"));
      const statistics = research.sources.filter((source) => source.survey_month && source.axis);
      const months = [...new Set(statistics.map((source) => source.survey_month))].sort();
      const period = months.length ? `（${months.join("、")}）` : "";
      rows.append(el("p", `自治体の公表統計${period}の${used.join("・")}を、合成した避難者の構成の参考にしました。`));
      for (const source of statistics) {
        const credit = el("p", source.license_note);
        const link = el("a", source.title);
        link.href = source.url;
        credit.append(" ", link);
        rows.append(credit);
      }
    } else if (window.HinanjoBrowserApi) {
      panel.hidden = false;
      rows.append(el("p", "このシナリオの年齢・世帯人数は、合成人口の既定値で生成しました。"));
    }
    const emergency = research?.emergency_places ?? [];
    if (emergency.length) {
      const list = el("details");
      const other = emergency.filter((place) => !place.shelter_id);
      list.append(el("summary", `指定緊急避難場所の資料 ${emergency.length}件`));
      for (const place of other) {
        const hazards = place.designation_hazards?.join("、");
        list.append(el("p", `${place.name} ${place.address ?? ""}${place.same_address_reported ? "（同一住所の避難所あり・施設ID未照合）" : ""}${hazards ? ` ／ 指定対象 ${hazards}` : ""}`));
      }
      rows.append(list);
    }
    if (!current) {
      if (shelters.length) rows.append(el("p", "施設を選ぶと所在地のハザードと標高を確認できます。"));
      return;
    }
    if (current.address) rows.append(el("p", current.address));
    if (current.latitude != null && current.longitude != null) {
      rows.append(el("p", `施設座標（WGS84） ${current.latitude}, ${current.longitude}`));
    }
    const facts = data?.facility_values?.[current.id] ?? {};
    for (const [key, label] of [["all_user_toilet", "誰でもトイレ"], ["elevator", "エレベーター"]]) {
      const value = facts[key];
      if (value != null) rows.append(el("p", `公表 ${label} ${value}（参照）`));
    }
    const units = { gross_area_m2: ["公表延床面積", " m²"], usable_sleeping_area_m2: ["公表就寝用面積", " m²"], capacity: ["公表収容人数", "人"], accessible_toilet_count: ["公表車いす対応トイレ", "基"], water_station_count: ["公表給水設備", "基"], water_ml: ["公表飲料水備蓄", " mL"], food_meal_units: ["公表食料備蓄", "食"] };
    const observed = new Set((preview.facility_design?.observations ?? [])
      .filter((item) => item.basis === "published").map((item) => item.subject));
    const adoptedStockSources = preview.scenario?.initial_stock?.source_ids ?? [];
    const stockSource = (key) => facts.value_sources?.[key] ?? facts.source_id;
    const applied = {
      gross_area_m2: observed.has("facility_gross_area_m2"),
      usable_sleeping_area_m2: observed.has("usable_sleeping_area_m2"),
      capacity: observed.has("facility_published_capacity"),
      accessible_toilet_count: observed.has("accessible_toilet_count"),
      water_station_count: observed.has("water_station_count"),
      water_ml: adoptedStockSources.includes(stockSource("water_ml")), food_meal_units: adoptedStockSources.includes(stockSource("food_meal_units")),
    };
    for (const [key, [label, unit]] of Object.entries(units)) {
      if (facts[key] !== undefined) {
        const source = research.sources.find((item) => item.id === stockSource(key));
        const asOf = source?.observed_on ? `、基準日 ${source.observed_on}` : "";
        rows.append(el("p", `${label} ${num(facts[key])}${unit}（${applied[key] ? "計算に使用" : "参照"}${asOf}）`));
      } else {
        rows.append(el("p", `${label} 未確認`));
      }
    }
    if ((facts.water_ml === undefined) !== (facts.food_meal_units === undefined)) {
      rows.append(el("p", "水と食料の両方を確認できないため、公表備蓄は初期在庫に採用していません。"));
    }
    const model = preview.scenario;
    const planning = preview.facility_design?.assumptions?.find((row) => row.subject === "planning_occupancy_density")?.value;
    if (planning) {
      rows.append(el("p", `合成平面での参考容量 ${num(planning.area_based_capacity)}人（就寝用の面積 ${num(planning.sleeping_usable_area_m2)} m²、1人あたり ${planning.area_density_m2_per_person} m²）／計算に使う容量 ${num(planning.capacity_used)}人`));
      if (facts.usable_sleeping_area_m2 != null) {
        rows.append(el("p", `公表就寝用面積での参考容量 ${Math.floor(facts.usable_sleeping_area_m2 / planning.area_density_m2_per_person)}人`));
      }
    }
    const basis = (key, observed) => observed ? "公表値" : preview.request?.field_origins?.[key] === "user" ? "利用者入力" : "モデルの仮定";
    const water = model?.facilities?.filter((item) => item.kind === "water_station").length ?? 0;
    const toilets = model?.facilities?.filter((item) => item.id.startsWith("accessible_toilet_")).length ?? 0;
    const stock = model?.initial_stock;
    rows.append(el("p", `モデルの車いす対応トイレ ${toilets}基（${basis("accessible_toilet_count", applied.accessible_toilet_count)}）`));
    rows.append(el("p", `モデルの給水設備 ${water}基（${basis("water_station_count", applied.water_station_count)}）`));
    if (stock) {
      const stockBasis = (key) => applied[key] ? "公表値" : preview.request?.operational_conditions?.initial_resources?.status === "entered" ? "利用者入力" : "モデルの仮定";
      rows.append(el("p", `初期飲料水 ${num(stock.water_ml / 1000)} L（${stockBasis("water_ml")}）、初期食料 ${num(stock.food_meal_units)}食（${stockBasis("food_meal_units")}）`));
    }
    const elevation = data?.elevation?.[current.id];
    const elevationStatus = data?.supplements?.elevation;
    rows.append(el("p", elevation ? `施設地点の地盤標高 ${num(elevation.metres)} m（${elevation.resolution ?? "解像度未確認"}）` :
      elevationStatus === "failed" ? "施設地点の標高を読み込めませんでした。" :
      elevationStatus === "no_data" ? "標高APIは施設地点を欠測として返しました。" : "施設地点の標高データは確認できませんでした。"));
    if (data?.ground && !data.expected_hazards?.includes("earthquake")) {
      rows.append(el("p", `施設地点の表層地盤（J-SHIS） ${data.ground.label}`));
    }
    renderPopulationMesh(rows, data?.population_mesh);
    for (const item of data?.map_links ?? []) {
      const link = el("a", item.title);
      link.href = item.url;
      link.target = "_blank";
      link.rel = "noopener noreferrer";
      const row = el("p");
      row.append(link);
      rows.append(row);
    }
    const labels = { flood: "洪水", inland_flood: "内水氾濫", tsunami: "津波", storm_surge: "高潮", landslide: "土砂災害", earthquake: "地震" };
    const matching = (data?.hazards ?? []).filter((item) => item.facility_id === current.id);
    for (const item of matching) {
      const source = research.sources.find((record) => record.id === item.source_id);
      const description = [source?.title ?? item.source_id, source?.indicator, source?.scenario].filter(Boolean).join("／");
      const results = {
        intersects: `${item.kind === "earthquake" ? "地点の値" : "区域に該当"} ${item.categories.join("、")}`,
        boundary: `区域の境界 ${item.categories.join("、")}`,
        no_intersection: "資料の対象範囲内・収録区域に該当なし",
        outside_coverage: "資料の対象範囲外",
        coverage_unknown: "収録区域に交差なし・資料対象範囲は未確認",
        unverified: item.categories?.length ? item.categories.join("、") : "施設地点を未確認",
      };
      rows.append(el("p", `${labels[item.kind]}（${description}） ${results[item.status] ?? "照合状況未確認"}`));
    }
    for (const kind of data?.expected_hazards ?? []) {
      if (!matching.some((item) => item.kind === kind)) {
        const failed = data.unavailable_hazards?.includes(kind) || data.supplements?.[kind] === "failed" || (kind === "earthquake" && data.supplements?.probability === "failed");
        rows.append(el("p", `${labels[kind]}の施設地点データは${failed ? "読み込みに失敗しました" : "未整備または未確認です"}。`));
      }
    }
    if (!data?.expected_hazards?.length) rows.append(el("p", "この施設のハザード照合データは未取得です。"));
  }
  $("regional-shelter").addEventListener("change", () => {
    const p = state.preview;
    const selected = p?.research?.open_data?.selected_shelter_id ?? p?.scenario?.provenance?.selected_shelter?.id ?? "";
    $("regional-refresh").disabled = !p || $("regional-shelter").value === selected;
    $("scenario-check").checked = false;
    $("scenario-check").disabled = !p?.can_start || $("regional-shelter").value !== selected;
    controls();
  });
  $("regional-refresh").addEventListener("click", async () => {
    const selected = $("regional-shelter").value;
    const code = state.preview?.request?.municipality_code;
    if (regionalChoice?.id !== (selected || null)) {
      clearOutages();
    }
    invalidateScenario();
    try {
      await previewScenario(selected || null, code);
    } catch (error) {
      $("blockers").replaceChildren(el("p", error.message, "warning-item"));
    }
  });
  function renderPreview() {
    const p = state.preview;
    if (!p) return;
    const r = p.request,
      s = p.scenario,
      f = p.facility_design;
    $("preview-result").hidden = false;
    $("preview-empty").hidden = true;
    $("preview-step").classList.add("current");
    // Made from the form alone, or with a text the AI read (#421, #583): whether it read it.
    const usage = p.llm_usage,
      source = s?.provenance?.scenario_input?.extraction_source,
      read =
        source === "structured_form"
          ? ["項目から作成"]
          : [
              llmModeLabel(usage?.mode),
              source === "prepare_llm"
                ? `AIが文を読み取りました（約$${Number(usage.spent_usd).toFixed(3)}）`
                : "AIを使えず、文に明示された値だけで読み取りました",
            ];
    $("preview-mode").textContent = [...read, "補完値を要確認"].join(" · ");
    $("preview-summary").textContent =
      `${r.municipality}での${disasterName(r.disaster)}を想定し、${r.evacuees}人・${num(r.duration_days)}日間の避難所運営を試算します。施設・人口は合成モデルです。`;
    $("condition-chips").replaceChildren(
      ...[
        r.municipality,
        disasterName(r.disaster),
        `${r.evacuees}人`,
        `${num(r.duration_days)}日間`,
      ].map((t) => el("span", t, "chip")),
    );
    $("facility-summary").replaceChildren(
      ...[
        ["避難スペース容量", `${f?.capacity_supported ?? "—"}人`],
        ["スタッフ", `${s.staff?.length ?? "—"}人`],
      ].map(([label, value]) => {
        const d = el("div", label);
        d.append(el("strong", value));
        return d;
      }),
    );
    $("scale-summary").replaceChildren(
      ...[
        ["想定避難者数", `${r.evacuees}人`],
        ["想定期間", `${num(r.duration_days)}日間`],
      ].map(([label, value]) => {
        const d = el("div", label);
        d.append(el("strong", value));
        return d;
      }),
    );
    $("input-origins").replaceChildren();
    for (const [key, label] of [
      ["municipality", "自治体"],
      ["disaster", "災害"],
      ["evacuees", "人数"],
      ["duration_days", "期間（日）"],
      ["gross_area_m2", "延床面積"],
      ["staff_count", "スタッフ数"],
      ["accessible_toilet_count", "車いす対応トイレ"],
    ]) {
      const row = el("div", undefined, "origin-row");
      row.append(
        el(
          "span",
          `${label}：${r[key] ?? (key === "staff_count" ? `${s.staff.length}人（生成）` : key === "gross_area_m2" ? `${num(f.geometry.width_m * f.geometry.height_m)} m²（生成）` : "未指定（生成仮定を参照）")}`,
        ),
        el(
          "span",
          r.field_origins?.[key] === "user"
            ? "入力値"
            : r.field_origins?.[key] === "llm_extracted"
              ? "文章から抽出"
              : "補完・仮定",
          "badge",
        ),
      );
      $("input-origins").append(row);
    }
    renderRegionalPreview(p);
    sourceRows($("preview-sources"), [
      ...(p.research?.sources || []),
      ...(s.provenance?.sources || []),
      ...(s.provenance?.assumptions || []),
      ...(f?.assumptions || []),
    ]);
    $("scenario-json").textContent = json(s);
    $("warnings").replaceChildren(
      ...(p.warnings || []).map((t) => el("p", t, "warning-item")),
    );
    $("blockers").replaceChildren(
      ...(p.approval_blockers?.length
        ? p.approval_blockers.map((t) => el("p", t, "warning-item"))
        : [
            el(
              "p",
              "承認ブロッカーはありません。補完値と警告を確認してください。",
              "quiet-message",
            ),
          ]),
    );
    $("scenario-check").checked = false;
    $("scenario-check").disabled = !p.can_start;
    state.mode = p.llm_usage?.mode ?? "未記録";
    drawMap(
      $("preview-map"),
      {
        geometry: f?.geometry,
        zones: f?.zones,
        agents: [],
        people: [],
        facilities: (f?.facilities || []).map((x) => ({
          ...x,
          point: f.geometry.facility_points[x.id],
        })),
        staff: [],
      },
      "normal",
      1,
    );
    drawPopulation(s);
    controls();
  }
  async function approveScenario() {
    const p = state.preview;
    if (!p?.can_start || !$("scenario-check").checked)
      throw new Error("確認と明示承認が必要です。");
    const runId = `run-${crypto.randomUUID()}`;
    await api(`${ownBase()}/scenario-approve`, {
      preview_id: p.preview_id,
      approved_hash: p.approved_hash,
      approved: true,
      run_id: runId,
    });
    clearTimeout(state.poll);
    state.project = ownProject();
    state.loadedRun = null;
    state.data = null;
    state.frame = null;
    state.run = runId;
    state.branch = "main";
    state.minute = 0;
    state.scope++;
    state.history = [];
    state.comparison = null;
    state.context = null;
    state.selected = null;
    state.selectedGroup = [];
    state.mapPan = { x: 0, y: 0 };
    state.zoom = 1;
    invalidateIntervention();
    state.preview = null;
    $("scenario-check").checked = false;
    $("scenario-check").disabled = true;
    $("start-step").classList.add("done");
    await refreshRuns();
    await refreshRun();
    show("simulation");
  }
  Object.assign(app, {
    newScenario, invalidateScenario, previewScenario, sourceRows, approveScenario,
  });
})();
