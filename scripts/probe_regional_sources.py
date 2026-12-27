"""Discover public regional source files on the feature-branch GitHub runner."""

import concurrent.futures
import json
import re
from urllib.parse import urlencode, urljoin
from urllib.request import Request, urlopen

PORTALS = (
    "https://catalog.data.metro.tokyo.lg.jp/api/3/action/package_search",
    "https://www.geospatial.jp/ckan/api/3/action/package_search",
    "https://www.city.yokohama.lg.jp/city-info/gyosei-kansa/shigoto/opendata/dataset/",
    "https://www.city.sumida.lg.jp/anzen_anshin/bousai/",
    "https://disaportal.gsi.go.jp/hazardmapportal/hazardmap/copyright/opendata.html",
    "https://www.j-shis.bosai.go.jp/api",
)
TERMS = ("墨田区 避難所", "墨田区 備蓄", "内水 浸水", "震度分布", "上尾市 避難所")


def probe(job):
    url, term = job
    try:
        with urlopen(
            Request(url, headers={"User-Agent": "ShelterSim regional-data research"}), timeout=22
        ) as response:
            data = response.read(2 * 2**20)
            print("HTTP", response.status, response.url)
            if term:
                for result in json.loads(data)["result"]["results"][:5]:
                    print(
                        "DATASET",
                        term,
                        result["title"],
                        result["name"],
                        [(item.get("name"), item.get("url")) for item in result["resources"]][:12],
                    )
            else:
                html = data.decode("utf-8", errors="replace")
                links = re.findall(
                    r'<a[^>]+href=["\']([^"\']+)["\'][^>]*>(.*?)</a>', html, re.S | re.I
                )
                for path, caption in links:
                    label = re.sub(r"<[^>]+>", "", caption).strip()
                    if re.search(
                        "避難所|備蓄|内水|震度|地盤|API|surface|pshm|meshinfo", label, re.I
                    ):
                        print("LINK", label[:150], urljoin(response.url, path))
    except (OSError, ValueError, KeyError) as error:
        print("FAIL", url, type(error).__name__, getattr(error, "code", ""))


def main():
    jobs = [
        (url + "?" + urlencode({"q": term, "rows": 5}), term)
        for url in PORTALS[:2]
        for term in TERMS
    ]
    jobs.extend((url, None) for url in PORTALS[2:])
    with concurrent.futures.ThreadPoolExecutor(max_workers=4) as pool:
        list(pool.map(probe, jobs))


if __name__ == "__main__":
    main()
