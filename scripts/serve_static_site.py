"""Serve the static site of scripts/build_static_site.py locally, as a static host would (#266).

    python scripts/serve_static_site.py SITE_DIR [--port 8000]

For checks on this machine only (it listens on 127.0.0.1). It serves the site's files at their
paths, `/` and a folder's path from its index.html, and a path without a file from the same path
with `.html` (`/admin` from admin.html), as Cloudflare Workers' static assets (where the site is
published, deploy/workers/wrangler.jsonc), Cloudflare Pages, GitHub Pages and Netlify do; the
standard library's http.server does not, which is why this exists. JavaScript modules (.mjs) and
WASM get their types. Anything else is 404, with the site's 404.html.
"""

from __future__ import annotations

import argparse
import functools
import json
import math
import re
import threading
from datetime import UTC, datetime
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from urllib.error import HTTPError
from urllib.parse import unquote, urlsplit
from urllib.request import HTTPRedirectHandler, build_opener

TYPES = {
    ".css": "text/css; charset=utf-8",
    ".html": "text/html; charset=utf-8",
    ".jpg": "image/jpeg",
    ".js": "text/javascript; charset=utf-8",
    ".json": "application/json; charset=utf-8",
    ".mjs": "text/javascript; charset=utf-8",
    ".txt": "text/plain; charset=utf-8",
    ".wasm": "application/wasm",
}


def resolve(site: Path, request_path: str) -> Path | None:
    """The file a static host serves for a request path, or None."""
    path = unquote(urlsplit(request_path).path)
    if not path.startswith("/") or "\\" in path or any(part == ".." for part in path.split("/")):
        return None
    candidate = (site / path.lstrip("/")).resolve()
    if candidate != site and site not in candidate.parents:
        return None
    if candidate.is_dir():
        candidate = candidate / "index.html"
    elif not candidate.is_file() and not path.endswith("/"):
        candidate = candidate.with_name(candidate.name + ".html")
    return candidate if candidate.is_file() else None


POINT_ROUTE = re.compile(r"/region-point/(\d{5})/(E\d{10,15})/([a-z_]+)")


RASTER = {
    "flood": "01_flood_l2_shinsuishin_data",
    "inland_flood": "02_naisui_data",
    "storm_surge": "03_hightide_l2_shinsuishin_data",
    "tsunami": "04_tsunami_newlegend_data",
    "debris_flow": "05_dosekiryukeikaikuiki",
    "steep_slope": "05_kyukeishakeikaikuiki",
    "landslide_area": "05_jisuberikeikaikuiki",
}


class _NoRedirect(HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):
        return None


def point_response(site: Path, request_path: str):
    """Mirror the public Worker for local demos, using only coordinates from the GSI assets."""
    path = urlsplit(request_path)
    match = POINT_ROUTE.fullmatch(path.path)
    if not match or path.query:
        return 404, b"", {}
    code, common_id, source = match.groups()
    if not common_id.startswith(f"E{code}") or common_id[-3] != "1":
        return 404, b"", {}
    try:
        registry = json.loads((site / "browser" / "gsi-shelters" / f"{code}.json").read_bytes())
        columns = registry["columns"]
        index = columns.index("共通ID")
        row = next((row for row in registry["rows"] if row[index] == common_id), None)
        if row is None:
            return 404, b"", {}
        lat = float(row[columns.index("緯度")])
        lon = float(row[columns.index("経度")])
    except (OSError, ValueError, TypeError, KeyError):
        return 404, b"", {}
    if not 20 <= lat <= 47 or not 122 <= lon <= 154:
        return 404, b"", {}
    dem = "https://cyberjapandata2.gsi.go.jp/general/dem/scripts/getelevation.php"
    jshis = "https://www.j-shis.bosai.go.jp/map/api"
    position = f"position={lon},{lat}&epsg=4326"
    urls = {
        "elevation": f"{dem}?lon={lon}&lat={lat}&outtype=JSON",
        "probability": (
            f"{jshis}/pshm/Y2024/AVR/TTL_MTTL/meshinfo.geojson?{position}&attr=T30_I55_PS"
        ),
        "ground": f"{jshis}/sstrct/V4/meshinfo.geojson?{position}",
    }
    headers = {"Content-Type": TYPES[".json"]}
    raster = source in RASTER
    if raster:
        scale = 2**17
        x = int((lon + 180) / 360 * scale)
        y = int((1 - math.asinh(math.tan(math.radians(lat))) / math.pi) / 2 * scale)
        urls[source] = f"https://disaportaldata.gsi.go.jp/raster/{RASTER[source]}/17/{x}/{y}.png"
    if source not in urls:
        return 404, b"", headers
    limit = 300000 if raster else 32000
    try:
        with build_opener(_NoRedirect()).open(urls[source], timeout=5) as response:
            data = response.read(limit + 1)
            content_type = response.headers.get_content_type()
        if len(data) > limit or raster and content_type != "image/png":
            return 502, b"", headers
        day = datetime.now(UTC).date().isoformat()
        if raster:
            return (
                200,
                data,
                {
                    "Content-Type": "image/png",
                    "X-Shelter-Point": f"{lat},{lon}",
                    "X-Source-Day": day,
                },
            )
        payload = json.dumps(
            {"latitude": lat, "longitude": lon, "retrieved_on": day, "data": json.loads(data)}
        ).encode()
    except HTTPError as error:
        return (404 if raster and error.code == 404 else 502), b"", headers
    except (OSError, ValueError):
        return 502, b"", headers
    return 200, payload, headers


class Handler(BaseHTTPRequestHandler):
    server_version = "SheltersimStaticSite/1"

    def __init__(self, *args: object, site: Path, **kwargs: object) -> None:
        self.site = site
        super().__init__(*args, **kwargs)  # type: ignore[arg-type]

    def do_GET(self) -> None:  # noqa: N802 - the base class's hook name
        self._answer(body=True)

    def do_HEAD(self) -> None:  # noqa: N802 - the base class's hook name
        self._answer(body=False)

    def _answer(self, *, body: bool) -> None:
        if self.path.startswith("/region-point/"):
            status, payload, headers = (
                point_response(self.site, self.path) if body else (404, b"", {})
            )
            self.send_response(status)
            for name, value in headers.items():
                self.send_header(name, value)
            self.send_header(
                "Cache-Control", "private, max-age=3600" if status == 200 else "no-store"
            )
            self.send_header("Content-Length", str(len(payload)))
            self.end_headers()
            if body:
                self.wfile.write(payload)
            return
        found = resolve(self.site, self.path)
        if found is None:
            missing = self.site / "404.html"
            payload = missing.read_bytes() if missing.is_file() else b"not found\n"
            self.send_response(404)
            self.send_header(
                "Content-Type", TYPES[".html"] if missing.is_file() else "text/plain; charset=utf-8"
            )
        else:
            payload = found.read_bytes()
            self.send_response(200)
            self.send_header(
                "Content-Type", TYPES.get(found.suffix.lower(), "application/octet-stream")
            )
        self.send_header("Content-Length", str(len(payload)))
        self.send_header("Cache-Control", "no-cache")
        self.end_headers()
        if body:
            self.wfile.write(payload)

    def log_message(self, format: str, *args: object) -> None:  # noqa: A002 - the base's name
        pass


def start(site: Path, host: str = "127.0.0.1", port: int = 0) -> ThreadingHTTPServer:
    """A server of `site` running in a thread; `server.server_port` is its port."""
    server = ThreadingHTTPServer((host, port), functools.partial(Handler, site=site.resolve()))
    threading.Thread(target=server.serve_forever, daemon=True).start()
    return server


def main() -> int:
    parser = argparse.ArgumentParser(
        description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter
    )
    parser.add_argument("site", type=Path, help="the output of build_static_site.py")
    parser.add_argument("--port", type=int, default=8000)
    parser.add_argument("--host", default="127.0.0.1")
    arguments = parser.parse_args()
    server = ThreadingHTTPServer(
        (arguments.host, arguments.port), functools.partial(Handler, site=arguments.site.resolve())
    )
    print(f"http://{arguments.host}:{server.server_port}/")
    try:
        server.serve_forever()
    except KeyboardInterrupt:
        pass
    finally:
        server.server_close()
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
