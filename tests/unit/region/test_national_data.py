"""Published national inputs stay small and can be tested without provider calls."""

import gzip
import json
import subprocess
from pathlib import Path

import pytest

from sheltersim.region.national_data import CENSUS, POPULATION_MESH, publish_national_data

ROOT = Path(__file__).resolve().parents[3]


def test_publish_mesh_and_census_in_independent_scoped_assets(tmp_path):
    source = tmp_path / "raw"
    source.mkdir()
    (source / POPULATION_MESH).write_bytes(
        gzip.compress(
            f"MLIT-500M-R6,{'3' * 64}\n523505513,2009.3,1637.1\n533946643,,0.0\n".encode()
        )
    )
    (source / CENSUS).write_bytes(
        gzip.compress(
            json.dumps(
                {
                    "schema_version": 1,
                    "household_table": "0003445278",
                    "regions": {"27218": ["8003006751", [11] * 16, [3] * 10]},
                }
            ).encode()
        )
    )
    site = tmp_path / "site"
    assert publish_national_data(source, site) == {"mesh": True, "census": True}
    assert json.loads((site / "population-mesh/523505.json").read_text())["cells"] == {
        "523505513": [2009.3, 1637.1],
    }
    assert json.loads((site / "population-mesh/533946.json").read_text())["cells"] == {
        "533946643": [None, 0.0],
    }
    assert json.loads((site / "census/27218.json").read_text())["ages"] == [11] * 16


def test_relay_and_browser_match_gsi_selection_and_raster_coverage():
    program = r"""
import assert from 'node:assert/strict';
import {regionPoint} from './deploy/workers/region_points.mjs';
import {meshCode, nationalRegionLoader} from './native/wasm/js/national_region.mjs';
import {rasterObservation, tilePoint} from './native/wasm/js/hazard_raster.mjs';
const latitude = 34.716597, longitude = 135.642082;
const id = 'GSI-E2721800049111';
const path = '/region-point/27218/E2721800049111/elevation';
const mesh = meshCode(Math.floor(latitude * 240), Math.floor((longitude - 100) * 160));
assert.equal(mesh, '523505513');
assert.deepEqual(tilePoint(latitude, longitude), {x:114921,y:52043,px:198,py:21});
assert.equal(rasterObservation('flood', [0,0,0,0]).status, 'coverage_unknown');
assert.deepEqual(rasterObservation('flood', [255,216,192,255]).categories, ['0.5 m以上3.0 m未満']);
const debris = rasterObservation('debris_flow', [165,0,33,255]);
assert.deepEqual(debris.categories, ['特別警戒区域・土石流']);
assert.equal(rasterObservation('flood', [1,2,3,255]).status,'unverified');
let upstream = 0;
const remote = async (url) => {
  upstream++;
  assert.match(url, /lon=135\.642082&lat=34\.716597/);
  return Response.json({elevation:6.8,hsrc:'1m（レーザ）'});
};
const registry = {fetch: async () => Response.json({
  columns:['共通ID','緯度','経度'],rows:[[id.slice(4),String(latitude),String(longitude)]],
})};
const wrong = new Request('https://test.invalid' + path.replace('27218/', '13107/'));
assert.equal((await regionPoint(wrong, registry, remote)).status,404);
assert.equal(upstream,0);
const point = async (requested) => {
  if (!requested.endsWith('/elevation')) return null;
  const request = new Request('https://test.invalid' + requested);
    const response = await regionPoint(request, registry, remote);
  return response.json();
};
const load = nationalRegionLoader({read: async () => null, point});
const research = {shelters:[{
  id, latitude, longitude, designation_type:'designated_shelter', municipality_code:'27218',
}]};
const result = await load(research,null,id,{point:true},[]);
assert.equal(result.elevation[id].metres,6.8);
assert.equal(upstream,1);
await load(research,null,id,{point:true},[]);
assert.equal(upstream,1);
const synthetic = await load(research,null,null,{point:true},[]);
assert.equal(synthetic,null);
assert.equal(upstream,1);
"""
    try:
        subprocess.run(
            ["node", "--input-type=module", "-e", program],
            cwd=ROOT,
            check=True,
            capture_output=True,
            text=True,
        )
    except FileNotFoundError:
        pytest.skip("Node is unavailable")
    except subprocess.CalledProcessError as error:
        pytest.fail(error.stderr)
