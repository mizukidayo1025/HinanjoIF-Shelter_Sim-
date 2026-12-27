"""Download reviewed public regional source files for the offline build."""

import concurrent.futures
import time
from pathlib import Path
from urllib.request import Request, urlopen


def download(target, name, url):
    for attempt in range(2):
        try:
            with urlopen(
                Request(url, headers={"User-Agent": "ShelterSim regional-data research"}),
                timeout=25,
            ) as response:
                data = response.read(45 * 2**20 + 1)
                if len(data) > 45 * 2**20:
                    raise ValueError("source is larger than the acquisition limit")
                (target / name).write_bytes(data)
                print("DOWNLOADED", name, len(data))
                return True
        except (OSError, ValueError) as error:
            print("FAIL", name, type(error).__name__, getattr(error, "code", ""))
            if attempt == 0 and isinstance(error, OSError):
                time.sleep(3)
            else:
                return False


def main():
    target = Path("regional-sources")
    target.mkdir(exist_ok=True)
    sources = {
        "hazard-portal.html": "https://disaportal.gsi.go.jp/maps/",
        "hazard-open-data.html": "https://disaportal.gsi.go.jp/hazardmapportal/hazardmap/copyright/opendata.html",
        "daito-jshis-quake.geojson": "https://www.j-shis.bosai.go.jp/map/api/pshm/Y2024/AVR/TTL_MTTL/meshinfo.geojson?attr=T30_I55_PS&position=135.642082,34.716597&epsg=4326",
        "daito-jshis-ground.geojson": "https://www.j-shis.bosai.go.jp/map/api/sstrct/V4/meshinfo.geojson?position=135.642082,34.716597&epsg=4326",
        "sumida-stores.csv": "https://www.city.sumida.lg.jp/kuseijoho/sumida_info/opendata/opendata_ichiran/bosai_data/bichikusoko_data.files/bichikusoko_20220301.csv",
        "sumida-list.html": "https://www.city.sumida.lg.jp/anzen_anshin/bousai/hinanjo/hinanjyoichiran.html",
        "sumida-inventory.html": "https://www.city.sumida.lg.jp/anzen_anshin/bousai/ku-taisaku/bitiku.html",
        "tokyo-intensity.csv": "https://www.opendata.metro.tokyo.lg.jp/soumu/0_keisokusinndo50m_tosinnnannbutyokka.csv",
        "tokyo-mesh.pdf": "https://www.opendata.metro.tokyo.lg.jp/soumu/8_50mcodetaikei.pdf",
        "koriyama-meta.json": "https://www.geospatial.jp/ckan/api/3/action/package_show?id=072036-044",
        "koriyama-1.zip": "https://www.geospatial.jp/ckan/dataset/39b3fc5d-fdb5-467b-8076-03aec0c15b86/resource/f243d0d6-fb4a-4030-8e12-9015b033a877/download/naisuihanran05miman.zip",
        "koriyama-2.zip": "https://www.geospatial.jp/ckan/dataset/39b3fc5d-fdb5-467b-8076-03aec0c15b86/resource/eba10db0-fad6-424d-81fe-678868254f2f/download/naisuihanran05-1.zip",
        "koriyama-3.zip": "https://www.geospatial.jp/ckan/dataset/39b3fc5d-fdb5-467b-8076-03aec0c15b86/resource/9fea4465-fde0-4d08-a1df-a074468c65e0/download/naisuihanran1-2.zip",
        "koriyama-4.zip": "https://www.geospatial.jp/ckan/dataset/39b3fc5d-fdb5-467b-8076-03aec0c15b86/resource/411b4626-425d-468c-b045-3f6f375ab62e/download/naisuihanran2-5.zip",
        "matsusaka-shelters.csv": "https://data.bodik.jp/dataset/14e2a0ea-0507-4ab7-a37b-2b921a8c990b/resource/d438b3d7-03dc-4305-a98c-7eb0e7a6cde4/download/evacuation-shelter.csv",
        "hikone-stocks.csv": "https://data.bodik.jp/dataset/c85e2a0d-7822-4a42-aa08-1c8677983c93/resource/6c45fdf3-0363-4cf9-b1b8-5280513df2c6/download/saigai_bichiku_list_20260331.csv",
    }
    sources.update(
        {
            "hazard-raster-util.js": "https://disaportal.gsi.go.jp/maps/js/rasterUtil.js",
            "hazard-maps.js": "https://disaportal.gsi.go.jp/maps/js/hazardmaps.js",
            "daito-flood.png": "https://disaportaldata.gsi.go.jp/raster/01_flood_l2_shinsuishin_data/17/114921/52043.png",
        }
    )
    legends = (
        "dosha_kiken.png",
        "keikai_dosekiryu.png",
        "keikai_jisuberi.png",
        "keikai_kyukeisya.png",
        "naisui_legend.png",
        "shinsui_legend3.png",
    )
    legend_root = "https://disaportal.gsi.go.jp/hazardmapportal/hazardmap/copyright/img"
    sources.update({name: f"{legend_root}/{name}" for name in legends})
    # Fetch the two files from BODIK serially to avoid parallel requests to that host.
    municipal = {
        name: url for name, url in sources.items() if url.startswith("https://data.bodik.jp/")
    }
    other = {name: url for name, url in sources.items() if name not in municipal}
    with concurrent.futures.ThreadPoolExecutor(max_workers=4) as pool:
        results = list(pool.map(lambda entry: download(target, *entry), other.items()))
    results.extend(download(target, name, url) for name, url in municipal.items())
    if not all(results):
        raise SystemExit(
            "Some official files could not be downloaded; keep the last verified data."
        )


if __name__ == "__main__":
    main()
