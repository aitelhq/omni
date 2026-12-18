"""Offline deployment check. Creates temporary volumes and no published ports."""
import hashlib
import json
import os
from pathlib import Path
import subprocess
import tempfile
import uuid
import time


def docker(*args, data=None, capture=True):
    return subprocess.run(["docker", *args], input=data, check=True,
                          stdout=subprocess.PIPE if capture else None).stdout


def main():
    prefix = "omni-smoke-" + uuid.uuid4().hex
    server = os.getenv("OMNI_IMAGE", "omni-stage3:dev")
    worker = os.getenv("OMNI_WORKER_IMAGE", "omni-stage3-worker:dev")
    fixture = os.getenv("OMNI_FIXTURE_IMAGE", "omni-stage3-fixture:dev")
    volumes = []
    base = ["run", "--pull=never", "--read-only", "--cap-drop=ALL",
            "--security-opt=no-new-privileges", "--network=none"]
    try:
        for mount in ("state", "secrets"):
            name = docker("volume", "create").decode().strip()
            volumes.append(name)
            base.extend(["-v", name + ":/" + mount])
        base.extend(["-e", "OMNI_KEY_FILE=/secrets/key"])

        def put(path, data):
            docker(*base, "-i", "--rm", "--entrypoint", "sh", server, "-c",
                   'umask 077 && cat > "$1"', "sh", path, data=data)

        def cli(*args):
            return docker("exec", prefix, "omni", *args).decode().strip()

        def start():
            docker(*base, "-d", "--name", prefix, server)

        def stop():
            docker("kill", "--signal=INT", prefix)
            assert docker("wait", prefix).strip() == b"0"

        def grant(path):
            return docker("exec", prefix, "cat", "/secrets/" + path)

        with tempfile.TemporaryDirectory() as tmp:
            ca = Path(tmp) / "ca.pem"
            key = Path(tmp) / "tls.key"
            subprocess.run(["openssl", "req", "-x509", "-newkey", "rsa:2048", "-nodes",
                            "-days", "1", "-subj", "/CN=localhost", "-addext",
                            "subjectAltName=IP:127.0.0.1", "-keyout", key, "-out", ca],
                           check=True, stderr=subprocess.DEVNULL)
            ca.chmod(0o644)
            put("/secrets/tls.key", key.read_bytes())
            put("/secrets/ca.pem", ca.read_bytes())
            put("/state/config.json", json.dumps({"listen": "127.0.0.1:8787",
                "tls": {"certificate": "/secrets/ca.pem", "private_key": "/secrets/tls.key"}}).encode())
            docker(*base, "--rm", server, "keygen", "/secrets/key")
            docker(*base, "--rm", server, "pair", "test", "--library", "demo",
                   "--token-file", "/secrets/phone")
            start()
            sandbox = ["run", "--pull=never", "-i", "--rm", "--read-only", "--cap-drop=ALL",
                       "--security-opt=no-new-privileges", "--network=container:" + prefix,
                       "-v", str(ca) + ":/ca.pem:ro"]

            def capture():
                return docker(*sandbox, fixture, data=grant("phone")).decode().strip()

            first, second = capture(), capture()
            stop()
            docker("rm", prefix)
            start()
            for recording in [first, second]:
                cli("archive", "--library", "demo", recording)
                impact = json.loads(cli("preview", "--library", "demo", recording))
                assert impact["chunks"] == 2 and impact["pcm_bytes"] == 19200
                spec = dict(library="demo", recording=recording, start=4500, end=5100,
                            operation="checksum", model="fixture-v1", config_digest="0"*64)
                put("/state/job.json", json.dumps(spec).encode())
                cli("enqueue", "/state/job.json")
            print("Encrypted recordings survived container replacement")

            def lease(name, ttl):
                return cli("lease", "--library", "demo", "--operation", "checksum",
                           "--ttl", str(ttl), "--out", "/secrets/" + name)

            lease("active", 120)
            other = lease("other", 1)
            run = [*sandbox, worker, "--ca", "/ca.pem", "--check-isolation"]
            docker(*run, "--other-job", other, data=grant("active"), capture=False)
            time.sleep(1.2)
            docker(*run, "--expect-denied", data=grant("other"), capture=False)
            assert lease("retry", 120) == other
            docker(*run, data=grant("retry"), capture=False)

            # Discover both adapters inside a networkless sandbox. Request a
            # cross-chunk range distinct from the previously completed jobs.
            adapters = [json.loads(docker("run", "--rm", "--pull=never", "--network=none",
                                         worker, "--adapter", name, "--describe"))
                        for name in ("batch", "stream")]
            pcm = (bytes(range(256)) * 37 + bytes(range(128))) * 2
            for mode, expected, ends in [("live", "stream", [4656, 4912, 5168, 5200]),
                                         ("backfill", "batch", [5200])]:
                spec.update(recording=first if mode == "live" else second, start=4400, end=5200)
                put("/state/job.json", json.dumps(spec).encode())
                job_id = cli("enqueue", "/state/job.json")
                manifest = dict(library="demo", job_id=job_id, mode=mode, languages=[],
                                hardware=["cpu"], adapters=adapters)
                put("/state/dispatch.json", json.dumps(manifest).encode())
                selection = json.loads(cli("dispatch", "/state/dispatch.json",
                                           "--out", "/secrets/" + mode))
                assert selection["adapter"] == "checksum-" + expected
                events = docker(*run, "--adapter", expected, data=grant(mode)).splitlines()
                assert len(events) == len(ends)
                for revision, (line, end) in enumerate(zip(events, ends), 1):
                    assert json.loads(line) == dict(version=1, schema="checksum.v1", job_id=job_id,
                        start=4400, end=end, revision=revision, final=end == 5200,
                        sha256=hashlib.sha256(pcm[8800:2*end]).hexdigest())
            print("Verified live revisions and offline backfill against source bytes")
            stop()
            print("Offline range, retry, expiration and network isolation passed")
    finally:
        subprocess.run(["docker", "rm", "-f", prefix], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        for volume in volumes:
            docker("volume", "rm", volume)


if __name__ == "__main__":
    main()
