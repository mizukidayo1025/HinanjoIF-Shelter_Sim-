// Read immutable snapshots prepared by region/open_data.py. External providers are contacted
// by the build, so rebuilding an approved Scenario never depends on an external request.
import { normalizeMunicipality, pyJson, PyFloat } from "./research.mjs";

export const HAZARDS = {
  flood: "洪水", inland_flood: "内水氾濫", tsunami: "津波", storm_surge: "高潮",
  landslide: "土砂災害", earthquake: "地震",
};

export function hazardKinds(disaster) {
  const value = disaster.toLowerCase();
  const terms = {
    flood: /洪水|浸水|河川氾濫|水害|flood|台風|typhoon/,
    inland_flood: /内水|inland|洪水|浸水|水害|台風|typhoon/,
    tsunami: /津波|tsunami/,
    storm_surge: /高潮|surge|台風|typhoon/,
    landslide: /土砂|崖崩れ|がけ崩れ|landslide|台風|typhoon/,
    earthquake: /地震|震災|earthquake/,
  };
  return Object.keys(HAZARDS).filter((kind) => terms[kind].test(value));
}

const validVersion = (value) => typeof value === "string" && /^[a-f0-9]{64}$/.test(value);
const validCode = (value) => typeof value === "string" && /^[0-9]{5}$/.test(value);

export function regionalLoader(read) {
  let index;
  const cache = new Map();
  function cached(path) {
    if (!cache.has(path)) {
      cache.set(path, read(path).catch((error) => {
        cache.delete(path);
        throw error;
      }));
      if (cache.size > 24) cache.delete(cache.keys().next().value);
    }
    return cache.get(path);
  }
  return async (request, gsi, casefold) => {
    index ??= read("index.json").catch((error) => {
      index = undefined;
      throw error;
    });
    const catalog = await index;
    if (catalog === null) return null;
    if (catalog.schema_version !== 1 || !catalog.regions) throw Error("invalid regional index");
    const name = normalizeMunicipality(request.municipality_query, casefold);
    const matches = Object.keys(gsi.codes).filter((code) =>
      gsi.codes[code].some(([normalized]) => normalized === name));
    const exact = Object.entries(catalog.regions)
      .filter(([, entry]) => normalizeMunicipality(entry.name, casefold) === name)
      .map(([code]) => code);
    const chosen = request.municipality_code;
    const knownCodes = [...new Set([...matches, ...exact])];
    const code = chosen ?? (knownCodes.length === 1 ? knownCodes[0] : null);
    if (!validCode(code) || !exact.includes(code) || (matches.length && !matches.includes(code))) return null;
    const version = catalog.regions[code]?.version;
    if (!validVersion(version)) throw Error("invalid regional snapshot version");
    const scopeMatches = (document) => document?.schema_version === 1
      && document.municipality_code === code && document.version === version;
    const prefix = `${code}-${version}`;
    const listed = catalog.regions[code].hazards ?? [];
    const requested = hazardKinds(request.disaster).filter((kind) => listed.includes(kind));
    const [document, layers] = await Promise.all([
      cached(`${prefix}.json`),
      Promise.allSettled(requested.map((kind) => cached(`${prefix}-${kind}.json`))),
    ]);
    if (!scopeMatches(document) || document.shelter_sha256 !== gsi.sha256
      || !document.sources || !document.facilities || !document.population || !document.elevation) {
      throw Error("regional snapshot does not match its index or GSI register");
    }
    const hazards = {};
    const unavailableHazards = [];
    for (const [index, result] of layers.entries()) {
      const kind = requested[index];
      const layer = result.value;
      if (result.status === "rejected" || !scopeMatches(layer) || layer.kind !== kind || !Array.isArray(layer.rows)) {
        cache.delete(`${prefix}-${kind}.json`);
        unavailableHazards.push(kind);
      } else {
        hazards[kind] = layer.rows;
      }
    }
    return { ...document, hazards, unavailableHazards };
  };
}

const decimalOrNull = (number) => number == null ? null : new PyFloat(number);

export function integrateOpenData(researched, regional, selectedId, error = false) {
  if (!regional && !selectedId && !error) return researched;
  const doc = researched.document;
  if (error) doc.warnings.push("地域データを取得または照合できませんでした。合成値と利用できる出典を表示します。");
  if (regional) {
    doc.emergency_places = (regional.emergency_places ?? []).map((place) => ({
      ...place, latitude: decimalOrNull(place.latitude), longitude: decimalOrNull(place.longitude),
    }));
    doc.emergency_register = regional.emergency_register ?? null;
    const shelters = new Map(doc.shelters.map((shelter) => [shelter.id, shelter]));
    for (const [id, record] of Object.entries(regional.facilities)) {
      let shelter = shelters.get(id);
      if (!shelter && id.startsWith("MUNI-") && record.source_id && record.name) {
        shelter = {
          id, name: record.name, address: record.address ?? null, capacity: null, area_m2: null,
          source_id: record.source_id, source_kind: "official", freshness: "unknown",
          designation_type: "designated_shelter", shelter_subtype: null,
          municipality_code: regional.municipality_code, municipality_name: regional.name,
          notes: ["自治体の公開一覧。現在の開設状況・利用可否は管理者に確認してください。"],
        };
        doc.shelters.push(shelter);
        shelters.set(id, shelter);
      }
      if (!shelter) continue;
      if (record.emergency_ids?.length) shelter.emergency_place_ids = record.emergency_ids;
      shelter.latitude = decimalOrNull(record.latitude);
      shelter.longitude = decimalOrNull(record.longitude);
      if (record.values_source_id) {
        shelter.capacity = record.values.capacity ?? null;
        shelter.area_m2 = decimalOrNull(record.values.gross_area_m2);
        shelter.metadata_source_id = record.values_source_id;
      }
    }
    const kinds = hazardKinds(doc.request.disaster);
    if (regional.unavailableHazards?.length) {
      doc.warnings.push(`配信済みのハザードデータを取得または照合できませんでした: ${regional.unavailableHazards.map((kind) => HAZARDS[kind]).join("、")}`);
    }
    const hazards = kinds.flatMap((kind) => regional.hazards[kind] ?? []).filter((entry) => entry.facility_id === selectedId);
    const elevation = Object.fromEntries(Object.entries(regional.elevation).filter(([id]) => id === selectedId)
      .map(([id, entry]) => [id, { ...entry, metres: new PyFloat(entry.metres) }]));
    const relevantIds = new Set([
      ...(regional.population.age_bands ?? []).flatMap((band) => band.source_ids),
      ...(regional.population.household_mix?.source_ids ?? []),
      ...hazards.map((entry) => entry.source_id),
      regional.ground?.source_id, regional.population_mesh?.source_id,
      ...Object.values(elevation).map((entry) => entry.source_id),
      doc.emergency_register?.source_id,
      ...Object.entries(regional.facilities).flatMap(([id, entry]) => [
        entry.source_id, entry.coordinate_source_id,
        ...(id === selectedId ? [entry.values_source_id, ...Object.values(entry.value_sources ?? {})] : []),
      ]),
    ].filter(Boolean));
    doc.sources.push(...[...relevantIds].map((id) => regional.sources[id]).filter(Boolean));
    const population = { ...regional.population };
    if (population.household_mix) {
      const mix = population.household_mix;
      population.household_mix = {
        ...mix, size_weights: Object.fromEntries(Object.entries(mix.size_weights)
          .map(([size, weight]) => [size, new PyFloat(weight)])),
      };
    }
    doc.open_data = {
      schema_version: 1, municipality_code: regional.municipality_code,
      ...(regional.version ? { version: regional.version, retrieved_at: regional.retrieved_at } : {}), ...population,
      selected_shelter_id: selectedId ?? null, hazards, elevation,
      expected_hazards: kinds,
      unavailable_hazards: regional.unavailableHazards ?? [],
      ...(regional.maps ? { map_links: regional.maps } : {}),
      ...(regional.supplements ? { supplements: regional.supplements } : {}),
      ...(regional.ground ? { ground: regional.ground } : {}),
      ...(regional.population_mesh ? { population_mesh: {
        ...regional.population_mesh,
        cells: regional.population_mesh.cells.map((cell) => ({
          ...cell, baseline: decimalOrNull(cell.baseline), projected: decimalOrNull(cell.projected),
        })),
      } } : {}),
      facility_values: Object.fromEntries(Object.entries(regional.facilities)
        .filter(([id, item]) => id === selectedId && item.values_source_id)
        .map(([id, item]) => [id, { ...item.values,
          ...(item.values.gross_area_m2 == null ? {} : { gross_area_m2: new PyFloat(item.values.gross_area_m2) }),
          ...(item.values.usable_sleeping_area_m2 == null ? {} : { usable_sleeping_area_m2: new PyFloat(item.values.usable_sleeping_area_m2) }),
          source_id: item.values_source_id, value_sources: item.value_sources ?? {} }])),
    };
    if (kinds.some((kind) => Object.hasOwn(regional.hazards, kind))) {
      doc.unknowns = doc.unknowns.filter((note) => !note.startsWith("数値ハザードデータProvider"));
      doc.provider_statuses = doc.provider_statuses.filter((status) => status.data_kind !== "hazard");
      doc.provider_statuses.push({
        data_kind: "hazard", status: "available", source_id: null,
        record_count: hazards.length, applicability: "facility points and configured datasets",
        message: "選択災害の施設地点別ハザードを公開スナップショットから取得しました。",
      });
    }
    if (regional.population.age_bands || regional.population.household_mix) {
      doc.unknowns = doc.unknowns.filter((note) => !note.startsWith("統計APIのアプリケーションID"));
      doc.provider_statuses = doc.provider_statuses.filter((status) => status.data_kind !== "population");
      doc.provider_statuses.push({
        data_kind: "population", status: "available", source_id: null,
        record_count: (regional.population.age_bands?.length ?? 0)
          + Object.keys(regional.population.household_mix?.size_weights ?? {}).length,
        applicability: "municipal census distributions for synthetic evacuees",
        message: "配信済みの自治体人口統計を合成人口の生成に使用しました。",
      });
    }
  } else if (selectedId) {
    doc.open_data = {
      schema_version: 1, selected_shelter_id: selectedId,
      expected_hazards: hazardKinds(doc.request.disaster),
      unavailable_hazards: error ? hazardKinds(doc.request.disaster) : [],
    };
  }
  if (selectedId && !doc.shelters.some((shelter) => shelter.id === selectedId && shelter.designation_type === "designated_shelter")) {
    return null;
  }
  return { document: doc, text: pyJson(doc) };
}
