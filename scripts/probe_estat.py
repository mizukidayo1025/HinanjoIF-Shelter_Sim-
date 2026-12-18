"""Measure e-Stat connectivity without printing request URLs or response bodies."""

import json
import os
import re
import sys
import time
from urllib.error import HTTPError, URLError
from urllib.parse import urlencode
from urllib.request import HTTPRedirectHandler, build_opener

BASE_URL = "https://api.e-stat.go.jp/rest/3.0/app/json"
SUPPORT_ID = re.compile(rb"support ID[^0-9]{0,40}([0-9]{6,25})\b", re.I)


class NoRedirect(HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):
        return None


def measure(method, params, app_id=None):
    report = {"method": method, "authenticated": bool(app_id)}
    if app_id:
        params = params | {"appId": app_id}
    start = time.monotonic()
    document = None
    try:
        with build_opener(NoRedirect()).open(
            f"{BASE_URL}/{method}?{urlencode(params)}", timeout=65
        ) as response:
            report.update(http_status=response.status, content_type=response.headers.get_content_type())
            body = response.read(32 * 2**20 + 1)
            if report["content_type"] == "application/json" and len(body) <= 32 * 2**20:
                document = next(iter(json.loads(body).values()))
                report["api_status"] = int(document["RESULT"]["STATUS"])
                listing = document.get("DATALIST_INF", {})
                statistics = document.get("STATISTICAL_DATA", {}).get("RESULT_INF", {})
                report["count"] = int(listing.get("NUMBER", statistics.get("TOTAL_NUMBER", 0)))
            elif b"Request Rejected" in body:
                report["error"] = "Request Rejected"
                match = SUPPORT_ID.search(body)
                if match:
                    report["support_id"] = match[1].decode("ascii")
            else:
                report["error"] = "unexpected response"
    except HTTPError as error:
        report.update(http_status=error.code, content_type=error.headers.get_content_type())
    except (URLError, OSError, ValueError, KeyError, TypeError, AttributeError, StopIteration) as error:
        report["error"] = type(error).__name__
    report["seconds"] = round(time.monotonic() - start, 3)
    print(json.dumps(report, ensure_ascii=False), flush=True)
    return document if report.get("api_status") == 0 else None


def main():
    app_id = os.environ.get("ESTAT_APP_ID")
    params = {"statsField": "02", "limit": "1"}
    measure("getStatsList", params)
    if not app_id:
        print("ESTAT_APP_ID is unavailable")
        return 1
    if measure("getStatsList", params, app_id) is None:
        return 1
    for table_id in ("0003445077", "0003445078", "0003445079", "0003445080", "0003445278"):
        doc = measure("getMetaInfo", {"statsDataId": table_id}, app_id)
        if not doc:
            continue
        meta = doc["METADATA_INF"]
        classes = meta["CLASS_INF"]["CLASS_OBJ"]
        print("META", json.dumps(meta["TABLE_INF"], ensure_ascii=False))
        for axis in classes:
            choices = axis["CLASS"]
            if axis["@id"] == "area":
                choices = [row for row in choices if row["@code"] in {"13107", "14100", "14101"}]
            print("CLASS", axis["@id"], json.dumps(choices, ensure_ascii=False))
    return 0


if __name__ == "__main__":
    sys.exit(main())
