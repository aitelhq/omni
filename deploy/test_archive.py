"""Conformance fixture for an isolated timeline with one synthetic transcript."""
import json
import subprocess
import time
from pathlib import Path
from urllib.error import HTTPError
from urllib.request import Request, urlopen


def check(url, key, reader="alex", library="demo"):
    def post(path, body, token="", expected=200):
        request = Request(url + path, json.dumps(body).encode(), {
            "Content-Type": "application/json", "Authorization": "Bearer " + token
        })
        try:
            with urlopen(request, timeout=10) as res:
                assert res.status == expected
                assert res.headers["cache-control"] == "no-store"
                return json.load(res) if expected == 200 else None
        except HTTPError as error:
            assert error.code == expected, error.code

    session = post("api/login", {"id": reader, "secret": key.read_text().strip()})["token"]
    issue = {"library": library, "scopes": ["metadata", "search", "source"], "ttl": 60}
    grant = post("api/grants", issue, session)
    token = grant["token"]
    archive = "v1/archive/"
    page = post(archive + "recordings", {"limit": 1}, token)
    assert len(page["items"]) == 1
    match = post(archive + "search", {"query": "Omni"}, token)[0]
    source = post(archive + "source", {k: match[k] for k in ("job", "recording")}, token)
    assert "Omni" in source["text"]
    post(archive + "export", {"recording": match["recording"], "start": 0, "end": 1}, token, 404)
    post("api/grants/" + grant["id"] + "/revoke", {}, session, 204)
    post(archive + "recordings", {}, token, 404)
    short = post("api/grants", dict(issue, ttl=1), session)
    time.sleep(1.1)
    post(archive + "recordings", {}, short["token"], 404)
    post("api/logout", {}, session, 204)


if __name__ == "__main__":
    import argparse
    parser = argparse.ArgumentParser()
    parser.add_argument("key", type=Path)
    args = parser.parse_args()
    with subprocess.Popen(["target/debug/omni", "timeline"], stdout=subprocess.PIPE, text=True) as proc:
        try:
            check(proc.stdout.readline().strip(), args.key)
        finally:
            proc.terminate()
