// Layers documented by the national Hazard Map Portal. A blank tile says nothing about coverage.
export const RASTER = {
  flood: ["01_flood_l2_shinsuishin_data", "flood", "河川洪水浸水想定区域", "想定最大規模"],
  inland_flood: ["02_naisui_data", "inland_flood", "内水浸水想定区域", "掲載自治体の想定"],
  storm_surge: ["03_hightide_l2_shinsuishin_data", "storm_surge", "高潮浸水想定区域", "想定最大規模"],
  tsunami: ["04_tsunami_newlegend_data", "tsunami", "津波浸水想定", "掲載都道府県の想定"],
  debris_flow: ["05_dosekiryukeikaikuiki", "landslide", "土石流の警戒区域", "公表指定区域"],
  steep_slope: ["05_kyukeishakeikaikuiki", "landslide", "急傾斜地の崩壊の警戒区域", "公表指定区域"],
  landslide_area: ["05_jisuberikeikaikuiki", "landslide", "地すべりの警戒区域", "公表指定区域"],
};

export function tilePoint(lat, lon) {
  const scale = 2 ** 17;
  const x = (lon + 180) / 360 * scale;
  const y = (1 - Math.asinh(Math.tan(lat * Math.PI / 180)) / Math.PI) / 2 * scale;
  return {
    x: Math.floor(x), y: Math.floor(y), px: Math.floor((x % 1) * 256), py: Math.floor((y % 1) * 256),
  };
}

export function rasterURL(type, lat, lon) {
  const { x, y } = tilePoint(lat, lon);
  return `https://disaportaldata.gsi.go.jp/raster/${RASTER[type][0]}/17/${x}/${y}.png`;
}

// Exact swatches from the portal's shinsui_legend3.png and naisui_legend.png.
const WATER_DEPTH = {
  f7f5a9: "0.5 m未満", ffffb3: "0.3 m未満", ffd8c0: "0.5 m以上3.0 m未満",
  f8e1a6: "0.5 m以上1.0 m未満", ffb7b7: "3.0 m以上5.0 m未満",
  ff9191: "5.0 m以上10.0 m未満", f285c9: "10.0 m以上20.0 m未満", dc7adc: "20.0 m以上",
};
const LANDSLIDE_ZONES = {
  debris_flow: ["e6c832", "a50021", "土石流"],
  steep_slope: ["fae600", "fa2800", "急傾斜地の崩壊"],
  landslide_area: ["ff9900", "b40028", "地すべり"],
};

export function rasterObservation(type, rgba) {
  const [r, g, b, alpha] = rgba;
  if (alpha === 0) return { status: "coverage_unknown", categories: [] };
  const rgb = [r, g, b].map((n) => n.toString(16).padStart(2, "0")).join("");
  const zone = LANDSLIDE_ZONES[type];
  if (alpha === 255 && zone && zone.slice(0, 2).includes(rgb)) {
    const designation = rgb === zone[0] ? "警戒区域" : "特別警戒区域";
    return { status: "intersects", categories: [`${designation}・${zone[2]}`] };
  }
  const shallow = type === "inland_flood" ? { f7f5a9: "0.1 m以上0.5 m未満", ffffb3: "0.1 m以上0.3 m未満" } : {};
  const depth = shallow[rgb] ?? WATER_DEPTH[rgb];
  if (alpha === 255 && !zone && depth) return { status: "intersects", categories: [depth] };
  // Never derive a legal designation or a numeric depth from an unrecognized image color.
  return { status: "unverified", categories: ["地図に着色あり・区分は公式地図を確認"] };
}
