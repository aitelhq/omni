"""Cross-surface regression against a disposable synthetic TLS recording."""
import json
import os
from pathlib import Path
import signal
import subprocess
import tempfile
from urllib.error import HTTPError
from urllib.request import Request, urlopen

from deploy.test_archive import check
from deploy.test_server import recording
from deploy.worker import request


def exercise(root):
    with recording(root, [bytes(32000)], 16000, 1) as (cli, host, _, tls, rec, _):
        spec = root / "job"
        grant = root / "grant"
        body = dict(library="demo", recording=rec, start=0, end=16000)
        spec.write_text(json.dumps(dict(body, operation="transcribe", model="fixture@1",
                                        config_digest="a" * 64)))
        job = cli("enqueue", spec)
        cli("lease", "--library", "demo", "--operation", "transcribe", "--out", grant)
        lease = json.loads(grant.read_text())
        result = json.dumps(dict(body, output=dict(type="transcript", text="서울 Omni")))
        assert request(host, tls, lease, "POST", result)[0] == 204
        for reader, library in [("alex", "demo"), ("guest", "unrelated")]:
            cli("add-reader", reader, "--library", library, "--out", root / reader)
        env = dict(os.environ, OMNI_HOME=str(root / "home"), OMNI_KEY_FILE=str(root / "key"))
        with subprocess.Popen(["target/debug/omni", "timeline"], env=env,
                              stdout=subprocess.PIPE, text=True) as server:
            try:
                url = server.stdout.readline().strip()
                check(url, root / "alex")

                def call(path, token="", data=None):
                    req = Request(url + "api/" + path,
                                  None if data is None else json.dumps(data).encode(),
                                  {"Content-Type": "application/json", "Authorization": "Bearer " + token})
                    try:
                        with urlopen(req, timeout=10) as response:
                            return json.load(response)
                    except HTTPError as error:
                        assert error.code == 404
                        assert error.read() == b""
                        return None

                def login(reader):
                    return call("login", data=dict(id=reader, secret=(root / reader).read_text()))["token"]

                guest = login("guest")
                user = login("alex")
                path = "recordings/" + rec
                assert call(path, guest) is None
                assert call("recordings/absent", guest) is None
                assert call(path + "/segments/" + job, guest) is None
                assert call(path + "/play", guest, dict(start=0, end=1)) is None
                assert call("search", guest, dict(query="서울")) == []
                assert call(path + "/summary", user, {})["claims"][0]["job"] == job
                impact = json.loads(cli("preview", "--library", "demo", rec))
                cli("delete", "--library", "demo", rec, "--confirm", impact["confirmation"])
                assert call(path, user) is None
                assert call("search", user, dict(query="서울")) == []
                assert call(path + "/summary", user, {}) is None
                cli("remove-reader", "alex")
                assert call("recordings", user, {}) is None
            finally:
                server.send_signal(signal.SIGINT)


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as directory:
        exercise(Path(directory))
