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
  function newScenario() {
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
    req.field_origins = origins;
    return req;
  }
  // The conditions are the form's: 自治体・災害種別・避難者数 are required there (#583). A text
  // is read only with the API on, by the AI (its fieldset is disabled while off, and its value
  // is then not sent at all): the text with the form's basic conditions is read first, and its
  // request completed by the form's fields, which win.
  async function previewScenario(selection = null, municipalityCode = null) {
    if (!$("scenario-form").reportValidity()) return;
    const version = state.inputVersion;
    let req = scenarioRequest();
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
      if (version !== state.inputVersion)
        throw new Error("入力が変更されました。再プレビューしてください。");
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
    const result = await api(`${ownBase()}/scenario-preview`, {
      text, request: req, ...(selection ? { selected_shelter_id: selection } : {}),
    });
    if (version !== state.inputVersion)
      throw new Error(
        "入力が変更されました。最新の条件で再プレビューしてください。",
      );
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
    select.replaceChildren(new Option("標準の合成施設", ""), ...shelters.map((item) => new Option(item.name, item.id)));
    select.value = selected;
    $("regional-refresh").disabled = true;
    const rows = $("regional-evidence");
    rows.replaceChildren();
    if (data?.age_bands || data?.household_mix) {
      const used = [data.age_bands && "年齢階級", data.household_mix && "世帯人数"].filter(Boolean);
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
    if (!current) {
      if (shelters.length) rows.append(el("p", "施設を選ぶと所在地のハザードと標高を確認できます。"));
      return;
    }
    const facts = data?.facility_values?.[current.id] ?? {};
    const units = { gross_area_m2: ["公表延床面積", " m²"], capacity: ["公表収容人数", "人"], accessible_toilet_count: ["公表車いす対応トイレ", "基"], water_ml: ["公表飲料水備蓄", " mL"], food_meal_units: ["公表食料備蓄", "食"] };
    const observed = new Set((preview.facility_design?.observations ?? [])
      .filter((item) => item.basis === "published").map((item) => item.subject));
    const stockAdopted = preview.scenario?.initial_stock?.source_ids?.includes(facts.source_id);
    const applied = {
      gross_area_m2: observed.has("facility_gross_area_m2"),
      capacity: observed.has("facility_published_capacity"),
      accessible_toilet_count: observed.has("accessible_toilet_count"),
      water_ml: stockAdopted, food_meal_units: stockAdopted,
    };
    for (const [key, [label, unit]] of Object.entries(units)) {
      if (facts[key] !== undefined) {
        rows.append(el("p", `${label} ${num(facts[key])}${unit}（${applied[key] ? "計算に使用" : "参照"}）`));
      }
    }
    if ((facts.water_ml === undefined) !== (facts.food_meal_units === undefined)) {
      rows.append(el("p", "水と食料の両方を確認できないため、公表備蓄は初期在庫に採用していません。"));
    }
    const elevation = data?.elevation?.[current.id];
    rows.append(el("p", elevation ? `施設地点の地盤標高 ${num(elevation.metres)} m（${elevation.resolution}）` : "施設地点の標高データは確認できませんでした。"));
    const labels = { flood: "洪水", inland_flood: "内水氾濫", tsunami: "津波", storm_surge: "高潮", landslide: "土砂災害", earthquake: "地震" };
    const matching = (data?.hazards ?? []).filter((item) => item.facility_id === current.id);
    for (const item of matching) {
      const title = research.sources.find((source) => source.id === item.source_id)?.title ?? item.source_id;
      const result = item.status === "intersects" ? item.categories.join("、") : "収録された区域との交差を確認できませんでした（安全性は未確認）";
      rows.append(el("p", `${labels[item.kind]}（${title}） ${result}`));
    }
    for (const kind of data?.expected_hazards ?? []) {
      if (!matching.some((item) => item.kind === kind)) rows.append(el("p", `${labels[kind]}の施設地点データは未取得です。`));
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
