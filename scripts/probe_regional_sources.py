"""Discover public regional source files on the feature-branch GitHub runner."""

import concurrent.futures
from pathlib import Path
from urllib.request import Request, urlopen


def download(target, name, url):
    try:
        with urlopen(
            Request(url, headers={"User-Agent": "ShelterSim regional-data research"}), timeout=45
        ) as response:
            data = response.read(45 * 2**20 + 1)
            if len(data) > 45 * 2**20:
                raise ValueError("source is larger than the acquisition limit")
            (target / name).write_bytes(data)
            print("DOWNLOADED", name, len(data), response.url)
    except (OSError, ValueError) as error:
        print("FAIL", name, type(error).__name__, getattr(error, "code", ""))


def main():
    target = Path("regional-sources")
    target.mkdir(exist_ok=True)
    sources = {
        "sumida-shelters.csv": "https://www.city.sumida.lg.jp/kuseijoho/sumida_info/opendata/opendata_ichiran/bosai_data/hinan_data.files/hinan_20220301.csv",
        "sumida-stores.csv": "https://www.city.sumida.lg.jp/kuseijoho/sumida_info/opendata/opendata_ichiran/bosai_data/bichikusoko_data.files/bichikusoko_20220301.csv",
        "sumida-list.html": "https://www.city.sumida.lg.jp/anzen_anshin/bousai/hinanjo/hinanjyoichiran.html",
        "sumida-inventory.html": "https://www.city.sumida.lg.jp/anzen_anshin/bousai/ku-taisaku/bitiku.html",
        "tokyo-intensity.csv": "https://www.opendata.metro.tokyo.lg.jp/soumu/0_keisokusinndo50m_tosinnnannbutyokka.csv",
        "tokyo-mesh.pdf": "https://www.opendata.metro.tokyo.lg.jp/soumu/8_50mcodetaikei.pdf",
        "tokyo-koto-mixed.csv": "https://www.opendata.metro.tokyo.lg.jp/kensetsu/R3/shinsui_koutounaibu.csv",
        "koriyama-meta.json": "https://www.geospatial.jp/ckan/api/3/action/package_show?id=072036-044",
        "koriyama-1.zip": "https://www.geospatial.jp/ckan/dataset/39b3fc5d-fdb5-467b-8076-03aec0c15b86/resource/f243d0d6-fb4a-4030-8e12-9015b033a877/download/naisuihanran05miman.zip",
        "koriyama-2.zip": "https://www.geospatial.jp/ckan/dataset/39b3fc5d-fdb5-467b-8076-03aec0c15b86/resource/eba10db0-fad6-424d-81fe-678868254f2f/download/naisuihanran05-1.zip",
        "koriyama-3.zip": "https://www.geospatial.jp/ckan/dataset/39b3fc5d-fdb5-467b-8076-03aec0c15b86/resource/9fea4465-fde0-4d08-a1df-a074468c65e0/download/naisuihanran1-2.zip",
        "koriyama-4.zip": "https://www.geospatial.jp/ckan/dataset/39b3fc5d-fdb5-467b-8076-03aec0c15b86/resource/411b4626-425d-468c-b045-3f6f375ab62e/download/naisuihanran2-5.zip",
        "sumida-kototoi.pdf": "https://www.city.sumida.lg.jp/anzen_anshin/bousai/hinanjo/hinanjyoichiran.files/kototoi.pdf",
        "bunkyo-shelters.csv": "https://www.city.bunkyo.lg.jp/documents/6059/kinkyuhinanbasyo-hinanjo.csv",
        "shinjuku-shelters.csv": "https://data.odp.jig.jp/viewcsv/jp/tokyo/shinjuku/715.csv",
        "sumida-stores-2016.csv": "https://www.city.sumida.lg.jp/kuseijoho/sumida_info/opendata/opendata_ichiran/gyoseikisosiryo/20160401/3.files/3-5-1.csv",
        "sumida-manual.html": "https://www.city.sumida.lg.jp/anzen_anshin/bousai/keikaku-manual/hinanjyo-manual.html",
        "jshis-pshm.html": "https://www.j-shis.bosai.go.jp/api-pshm-meshinfo",
        "jshis-sstruct.html": "https://www.j-shis.bosai.go.jp/api-sstruct-meshinfo",
        "jshis-prob-map.geojson": "https://www.j-shis.bosai.go.jp/map/api/pshm/Y2020/AVR/TTL_MTTL/PROB/meshinfo.geojson?position=139.811318,35.718654&epsg=4612&attr=T30_I55_PS",
        "jshis-surface-map.geojson": "https://www.j-shis.bosai.go.jp/map/api/sstrct/V4/meshinfo.geojson?position=139.811318,35.718654&epsg=4612",
        "higashimurayama-stock.csv": "https://www.geospatial.jp/ckan/dataset/c26f609d-a04a-4500-b59c-12a943173564/resource/90afb35b-9fcf-424e-a85c-0217c6ac73c9/download/bosaibichiku.csv",
        "higashimurayama-meta.json": "https://www.geospatial.jp/ckan/api/3/action/package_show?id=13213-113",
        "mitaka-shelters.csv": "https://www.city.mitaka.lg.jp/c_service/074/attached/attach_74205_1.csv",
        "chofu.xlsx": "https://www.city.chofu.lg.jp/documents/4684/4.xlsx",
        "tokyo-catalog-stock.json": "https://catalog.data.metro.tokyo.lg.jp/api/3/action/package_search?q=%E9%81%BF%E9%9B%A3%E6%89%80%20%E5%82%99%E8%93%84&rows=45",
        "national-catalog-stock.json": "https://www.geospatial.jp/ckan/api/3/action/package_search?q=%E5%82%99%E8%93%84&rows=45",
        "national-catalog-capacity.json": "https://www.geospatial.jp/ckan/api/3/action/package_search?q=%E9%81%BF%E9%9B%A3%E6%89%80%20%E5%8F%8E%E5%AE%B9&rows=30",
        "jshis-api.html": "https://www.j-shis.bosai.go.jp/api-list",
        "jshis-faq.html": "https://www.j-shis.bosai.go.jp/faq-api-response",
        "jshis-karte.html": "https://www.j-shis.bosai.go.jp/karte-utilization",
        "jshis-home.html": "https://www.j-shis.bosai.go.jp/",
        "jshis-prob.geojson": "https://www.j-shis.bosai.go.jp/api/pshm/Y2020/AVR/TTL_MTTL/PROB/meshinfo.geojson?position=139.811318,35.718654&epsg=4612&attr=T30_I55_PS",
        "jshis-surface.geojson": "https://www.j-shis.bosai.go.jp/api/sstrct/V4/meshinfo.geojson?position=139.811318,35.718654&epsg=4612",
    }
    with concurrent.futures.ThreadPoolExecutor(max_workers=5) as pool:
        list(pool.map(lambda entry: download(target, *entry), sources.items()))


if __name__ == "__main__":
    main()
