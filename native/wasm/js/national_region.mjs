import { PyFloat } from "./research.mjs";
import { RASTER, rasterObservation, tilePoint } from "./hazard_raster.mjs";

const DEM = {
  id: "GSI-DEM-POINT", title: "国土地理院 標高API", publisher: "国土地理院",
  url: "https://cyberjapandata2.gsi.go.jp/general/dem/scripts/getelevation.php",
  edition: "地点照会時の配信版", indicator: "DEM地盤標高（m）",
  license_note: "国土地理院の標高データを使用。",
};
const GROUND = {
  id: "JSHIS-V4-GROUND", title: "J-SHIS 表層地盤データ", publisher: "防災科学技術研究所",
  url: "https://www.j-shis.bosai.go.jp/api-sstruct-meshinfo",
  edition: "V4", indicator: "微地形区分・AVS30・最大速度増幅率",
  license_note: "防災科学技術研究所 J-SHIS の公開データを地点照合・加工。",
};
const PROBABILITY = {
  id: "JSHIS-Y2024-AVR-I55", title: "J-SHIS 確率論的地震動予測地図", publisher: "防災科学技術研究所",
  url: "https://www.j-shis.bosai.go.jp/api-pshm-meshinfo",
  edition: "2024年版（NIED作成版）", indicator: "30年以内に震度6弱以上となる確率",
  scenario: "全地震・平均ケース", license_note: GROUND.license_note,
};
const MESH = {
  id: "MLIT-500M-R6", title: "国土数値情報 500 mメッシュ別将来推計人口", publisher: "国土交通省",
  url: "https://nlftp.mlit.go.jp/ksj/gml/datalist/KsjTmplt-mesh500r6.html",
  edition: "2024年度（R6国政局推計）", indicator: "2020年基準人口・2050年推計人口",
  license_note: "国土数値情報（CC BY 4.0）の2020年国勢調査に基づく配分値と将来推計値を500 mメッシュ単位で表示。",
};
const CENSUS = [
  { id: "ESTAT-NATIONAL-2020-AGE", title: "令和2年国勢調査 小地域 年齢（5歳階級・4区分）別人口", axis: "age" },
  { id: "ESTAT-NATIONAL-2020-HOUSEHOLD", table: "0003445278", title: "令和2年国勢調査 表6-3-1 世帯人員別一般世帯数", axis: "household" },
];

const scalar = (value) => value instanceof PyFloat ? value.value : value;
const pad = (number) => String(number).padStart(2, "0");
const official = (source) => ({ ...source, source_kind: "official", freshness: "unknown" });
const dated = (source, point) => official({
  ...source,
  ...(/^\d{4}-\d{2}-\d{2}$/.test(point.retrieved_on ?? "") ? { retrieved_on: point.retrieved_on } : {}),
});

// A half third-level mesh has 15 arcseconds of latitude and 22.5 of longitude.
export function meshCode(y, x) {
  const a = Math.floor(y / 160), b = Math.floor(x / 160);
  y %= 160;
  x %= 160;
  return `${pad(a)}${pad(b)}${Math.floor(y / 20)}${Math.floor(x / 20)}${Math.floor(y % 20 / 2)}${Math.floor(x % 20 / 2)}${1 + 2 * (y % 2) + x % 2}`;
}

function censusSources(code, ageTable) {
  return CENSUS.map((source) => official({
    ...source, publisher: "総務省統計局", url: `https://www.e-stat.go.jp/dbview?sid=${source.table ?? ageTable}`,
    edition: "2020-10", survey_month: "2020-10", geographic_scope: `自治体コード ${code}`,
    license_note: "政府統計の総合窓口（e-Stat）。避難所IF！が集計・加工。",
  }));
}

function readCensus(document, code) {
  if (document === null) return null;
  const { ages, households } = document;
  const counts = (items, size) => Array.isArray(items) && items.length === size
    && items.every((n) => Number.isSafeInteger(n) && n >= 0 && n <= 1e9)
    && items.some((n) => n > 0);
  if (document.schema_version !== 1 || document.municipality_code !== code || !/^80030067\d{2}$/.test(document.age_table ?? "") || (ages !== null && !counts(ages, 16)) || (households !== null && !counts(households, 10)) || (ages === null && households === null)) {
    throw Error("census does not match the municipality or axis");
  }
  return {
    ...(ages ? { age_bands: ages.map((count, i) => ({
      label: i === 15 ? "75歳以上" : `${5 * i}～${5 * i + 4}歳`,
      age_min: 5 * i, age_max: i === 15 ? 120 : 5 * i + 4,
      population_count: count, source_ids: [CENSUS[0].id],
    })) } : {}),
    ...(households ? { household_mix: {
      source_ids: [CENSUS[1].id],
      size_weights: Object.fromEntries(households.map((count, i) => [i + 1, count])),
    } } : {}),
  };
}

function jshisLabel(type, document, lat, lon) {
  if (document?.status !== "Success" || document.features?.length !== 1) return null;
  const meta = document.metaData;
  const feature = document.features[0];
  const p = feature.properties;
  const ring = feature.geometry?.type === "Polygon" && feature.geometry.coordinates?.[0];
  if (!/^\d{10}$/.test(meta?.meshcode ?? "") || meta.meshcode !== p?.meshcode || !ring
    || !ring.length || !ring.every(([x, y]) => Number.isFinite(x) && Number.isFinite(y))) return null;
  const xs = ring.map(([x]) => x), ys = ring.map(([, y]) => y);
  if (lon < Math.min(...xs) || lon > Math.max(...xs) || lat < Math.min(...ys) || lat > Math.max(...ys)) return null;
  const number = (value) => typeof value === "string" && /^\d+(\.\d+)?$/.test(value) ? Number(value) : NaN;
  if (type === "probability" && meta.version === "Y2024" && meta.case === "AVR" && meta.eqcode === "TTL_MTTL") {
    const chance = number(p.T30_I55_PS);
    if (chance >= 0 && chance <= 1) return `30年以内に震度6弱以上 ${(chance * 100).toFixed(2)} %（250 mメッシュ ${p.meshcode}）`;
  }
  if (type === "ground" && meta.version === "V4" && typeof p.JNAME === "string" && p.JNAME.length <= 80 && p.JNAME.trim()) {
    const avs = number(p.AVS), arv = number(p.ARV);
    if (avs > 0 && avs <= 2000 && arv > 0 && arv < 30) return `${p.JNAME}、AVS30 ${avs} m/s、最大速度増幅率 ${arv}（250 mメッシュ ${p.meshcode}）`;
  }
  return null;
}

export function nationalRegionLoader({ read, point, tile }) {
  const cache = new Map();
  function cached(key, load, keepMissing = false) {
    if (!cache.has(key)) {
      const pending = load().then((value) => {
        if (value == null && !keepMissing && cache.get(key) === pending) cache.delete(key);
        return value;
      }, (error) => {
        if (cache.get(key) === pending) cache.delete(key);
        throw error;
      });
      cache.set(key, pending);
      if (cache.size > 48) cache.delete(cache.keys().next().value);
    }
    return cache.get(key);
  }

  async function nearbyMesh(lat, lon) {
    const centerY = Math.floor(lat * 240), centerX = Math.floor((lon - 100) * 160);
    const codes = Array.from({ length: 25 }, (_, i) =>
      meshCode(centerY + 2 - Math.floor(i / 5), centerX - 2 + i % 5));
    const tiles = new Map(await Promise.all([...new Set(codes.map((code) => code.slice(0, 6)))].map(async (block) => [
      block, await cached(`population-mesh/${block}.json`, () => read(`population-mesh/${block}.json`), true),
    ])));
    const hashes = new Set();
    for (const [block, data] of tiles) {
      if (data === null) continue;
      if (data.schema_version !== 1 || data.block !== block || !/^[0-9a-f]{64}$/.test(data.upstream_sha256) || !data.cells) {
        throw Error("invalid grid data");
      }
      hashes.add(data.upstream_sha256);
    }
    if (hashes.size > 1) throw Error("inconsistent mesh versions");
    if (hashes.size === 0) return null;
    const cells = codes.map((code) => {
      const value = tiles.get(code.slice(0, 6))?.cells[code];
      const good = (n) => n === null || Number.isFinite(n) && n >= 0 && n <= 1e6;
      if (value !== undefined && (!Array.isArray(value) || value.length !== 2 || !value.every(good))) throw Error("invalid mesh count");
      return { code, baseline: value?.[0] ?? null, projected: value?.[1] ?? null };
    });
    return { source: official({ ...MESH, upstream_sha256: [...hashes][0] }), cells, center: codes[12] };
  }

  return async (doc, existing, selectedId, capabilities, kinds) => {
    const shelter = doc.shelters.find((item) => item.id === selectedId && item.designation_type === "designated_shelter");
    const code = shelter?.municipality_code ?? existing?.municipality_code ?? doc.shelter_register?.resolved_municipality_code;
    if (!/^\d{5}$/.test(code ?? "")) return existing;
    const found = { census: "unavailable" };
    const regional = {
      ...existing, municipality_code: code, sources: { ...existing?.sources },
      facilities: existing?.facilities ?? {}, population: { ...existing?.population },
      elevation: { ...existing?.elevation }, hazards: { ...existing?.hazards },
      supplements: found,
    };
    const census = async () => {
      if (!capabilities.census || regional.population.age_bands && regional.population.household_mix) return;
      const name = `census/${code}.json`;
      const document = await cached(name, () => read(name), true);
      const data = readCensus(document, code);
      if (!data) return;
      regional.population = { ...data, ...regional.population };
      for (const source of censusSources(code, document.age_table)) regional.sources[source.id] = source;
      found.census = "available";
    };
    if (regional.population.age_bands && regional.population.household_mix) found.census = "available";
    const published = regional.facilities[selectedId];
    const lat = published?.latitude ?? scalar(shelter?.latitude);
    const lon = published?.longitude ?? scalar(shelter?.longitude);
    const hasPoint = lat >= 20 && lat <= 47 && lon >= 122 && lon <= 154 && !!shelter;
    const jobs = [["census", census]];
    if (hasPoint) {
      regional.maps = [
        { title: "地理院地図（地形・土地の成り立ち）", url: `https://maps.gsi.go.jp/#16/${lat}/${lon}` },
        { title: "重ねるハザードマップ（洪水・内水・高潮・津波・土砂災害）", url: `https://disaportal.gsi.go.jp/maps/?ll=${lat},${lon}&z=16` },
      ];
      if (capabilities.mesh) jobs.push(["mesh", async () => {
        const result = await nearbyMesh(lat, lon);
        found.mesh = result ? "available" : "unavailable";
        if (!result) return;
        regional.population_mesh = { source_id: result.source.id, center: result.center, cells: result.cells };
        regional.sources[result.source.id] = result.source;
      }]);
      if (capabilities.point && /^GSI-E\d{10,15}$/.test(selectedId)) {
        const jobsForPoint = [
          ["elevation", DEM, !regional.elevation[selectedId]],
          ["ground", GROUND, !regional.hazards.earthquake?.some((row) => row.facility_id === selectedId && row.source_id === GROUND.id && row.status === "intersects")],
          ["probability", PROBABILITY, kinds.includes("earthquake") && !regional.hazards.earthquake?.some((row) => row.facility_id === selectedId && row.source_id === PROBABILITY.id && row.status === "intersects")],
        ];
        for (const [type, source, needed] of jobsForPoint) if (needed) jobs.push([type, async () => {
          const path = `/region-point/${code}/${selectedId.slice(4)}/${type}`;
          const result = await cached(path, () => point(path), true);
          if (!result || result.latitude !== lat || result.longitude !== lon) {
            found[type] = "unavailable";
            return;
          }
          const { data } = result;
          if (type === "elevation") {
            if (data?.elevation === "-----") { found.elevation = "no_data"; return; }
            if (!Number.isFinite(data?.elevation) || data.elevation < -200 || data.elevation > 4000) throw Error("invalid DEM elevation");
            regional.elevation[selectedId] = {
              metres: data.elevation, source_id: source.id,
              resolution: typeof data.hsrc === "string" && data.hsrc ? data.hsrc.slice(0, 40) : null,
            };
          } else {
            const label = jshisLabel(type, data, lat, lon);
            if (label === null) { found[type] = "unavailable"; return; }
            if (type === "ground") regional.ground = { label, source_id: source.id };
            if (kinds.includes("earthquake")) {
              regional.hazards.earthquake = [
                ...(regional.hazards.earthquake ?? []).filter((row) => !(row.facility_id === selectedId && row.source_id === source.id)),
                { kind: "earthquake", facility_id: selectedId, source_id: source.id, status: "intersects", categories: [label] },
              ];
            }
          }
          found[type] = "available";
          regional.sources[source.id] = dated(source, result);
        }]);
        if (tile) for (const [type, [, kind, title, scenario]] of Object.entries(RASTER)) {
          if (!kinds.includes(kind) || regional.hazards[kind]?.some((row) =>
            row.facility_id === selectedId && (["intersects", "boundary", "no_intersection"].includes(row.status)
              || row.source_id === `GSI-HAZARD-RASTER-${type.toUpperCase()}`))) continue;
          jobs.push([kind, async () => {
            const path = `/region-point/${code}/${selectedId.slice(4)}/${type}`;
            const result = await cached(path, () => tile(path, tilePoint(lat, lon)), true);
            if (!result || result.latitude !== lat || result.longitude !== lon) return;
            const source = dated({
              id: `GSI-HAZARD-RASTER-${type.toUpperCase()}`, title, publisher: "国土地理院",
              url: "https://disaportal.gsi.go.jp/hazardmapportal/hazardmap/copyright/opendata.html",
              edition: "地点照会時の配信版（ズーム17）", scenario,
              indicator: "公式地図タイルの施設地点の画素",
              license_note: "重ねるハザードマップの公表タイルを地点照合。",
            }, result);
            regional.hazards[kind] = [
              ...(regional.hazards[kind] ?? []),
              { kind, facility_id: selectedId, source_id: source.id, ...rasterObservation(type, result.pixel) },
            ];
            regional.sources[source.id] = source;
          }]);
        }
      }
    }
    if (!hasPoint && !existing && !capabilities.census) return null;
    await Promise.all(jobs.map(async ([name, task]) => {
      try { await task(); } catch { found[name] = "failed"; }
    }));
    return regional;
  };
}
