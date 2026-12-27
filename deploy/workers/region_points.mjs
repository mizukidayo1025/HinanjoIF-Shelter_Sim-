import { RASTER, rasterURL } from "../../native/wasm/js/hazard_raster.mjs";

// Read public data only for a designated shelter in the site's published GSI register.
const ROUTE = /^\/region-point\/(\d{5})\/(E\d{10,15})\/([a-z_]+)$/;
const DEM = "https://cyberjapandata2.gsi.go.jp/general/dem/scripts/getelevation.php";
const JSHIS = "https://www.j-shis.bosai.go.jp/map/api/";
const MAX_BYTES = 32000;

export async function regionPoint(request, assets, fetchSource = fetch) {
  const path = new URL(request.url);
  const match = ROUTE.exec(path.pathname);
  if (!match || path.search || request.method !== "GET") return new Response(null, { status: 404 });
  const [, code, id, source] = match;
  const raster = Object.hasOwn(RASTER, source);
  if (!raster && !["elevation", "probability", "ground"].includes(source)) return new Response(null, { status: 404 });
  // Public common ID ends with the shelter/emergency, category and branch digits.
  if (!id.startsWith(`E${code}`) || id.at(-3) !== "1") return new Response(null, { status: 404 });
  try {
    const registry = await assets.fetch(new Request(new URL(`/browser/gsi-shelters/${code}.json`, path)));
    if (!registry.ok) return new Response(null, { status: 404 });
    const { columns, rows } = await registry.json();
    const at = (column) => columns.indexOf(column);
    const row = rows.find((item) => item[at("共通ID")] === id);
    if (!row || !row[at("緯度")] || !row[at("経度")]) return new Response(null, { status: 404 });
    const lat = Number(row[at("緯度")]), lon = Number(row[at("経度")]);
    if (!(lat >= 20 && lat <= 47 && lon >= 122 && lon <= 154)) return new Response(null, { status: 404 });
    const position = `${lon},${lat}`;
    const url = raster ? rasterURL(source, lat, lon) : {
      elevation: `${DEM}?lon=${lon}&lat=${lat}&outtype=JSON`,
      probability: `${JSHIS}pshm/Y2024/AVR/TTL_MTTL/meshinfo.geojson?position=${position}&epsg=4326&attr=T30_I55_PS`,
      ground: `${JSHIS}sstrct/V4/meshinfo.geojson?position=${position}&epsg=4326`,
    }[source];
    const response = await fetchSource(url, {
      redirect: "error", signal: AbortSignal.timeout(5000),
      cf: { cacheEverything: true, cacheTtlByStatus: { "200": 86400, "300-599": 0 } },
    });
    if (raster && response.status === 404) return new Response(null, { status: 404 });
    if (!response.ok || !response.body) return new Response(null, { status: 502 });
    const limit = raster ? 300000 : MAX_BYTES;
    const chunks = [];
    const reader = response.body.getReader();
    let bytes = 0;
    for (;;) {
      const { done, value } = await reader.read();
      if (done) break;
      bytes += value.length;
      if (bytes > limit) {
        await reader.cancel();
        return new Response(null, { status: 502 });
      }
      chunks.push(value);
    }
    const day = new Date().toISOString().slice(0, 10);
    if (raster) {
      if (response.headers.get("Content-Type")?.split(";")[0] !== "image/png") return new Response(null, { status: 502 });
      return new Response(new Blob(chunks), {
        headers: { "Content-Type": "image/png", "Cache-Control": "public, max-age=3600", "X-Shelter-Point": `${lat},${lon}`, "X-Source-Day": day },
      });
    }
    const data = JSON.parse(await new Blob(chunks).text());
    return Response.json({ latitude: lat, longitude: lon, retrieved_on: day, data }, {
      headers: { "Cache-Control": "public, max-age=3600" },
    });
  } catch {
    return new Response(null, { status: 502 });
  }
}
