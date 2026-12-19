"""Run a disposable offline operator drill with built binaries on Linux or macOS."""
import base64
from contextlib import contextmanager
import http.client
import json
import os
from pathlib import Path
import re
import select
import signal
import socket
import ssl
import subprocess
import sys
import tempfile
import time
from urllib.parse import urlsplit


def check(ok, message):
    if not ok:
        raise RuntimeError(message)


@contextmanager
def service(env, name):
    with subprocess.Popen(["target/debug/omni", name], env=env,
                          stdout=subprocess.PIPE, text=True) as proc:
        try:
            yield proc
        finally:
            if proc.poll() is None:
                proc.send_signal(signal.SIGINT)
            try:
                proc.wait(timeout=10)
            except subprocess.TimeoutExpired:
                proc.kill()
                raise
            check(proc.returncode == 0, name + " failed")


def drill(root, stall=False):
    key, token, cert, tls = (root / n for n in ("vault", "token", "cert", "tls"))
    home = root / "initial"
    env = {"PATH": os.environ["PATH"], "HOME": str(root),
           "OMNI_KEY_FILE": str(key), "OMNI_HOME": str(home)}

    def cli(*args):
        return subprocess.check_output(["target/debug/omni", *args],
                                       env=env, text=True, timeout=30).strip()

    subprocess.run(["openssl", "req", "-x509", "-newkey", "rsa:2048", "-nodes",
                    "-days", "1", "-subj", "/CN=localhost", "-addext",
                    "subjectAltName=IP:127.0.0.1", "-addext",
                    "basicConstraints=critical,CA:FALSE", "-keyout", tls,
                    "-out", cert], check=True, stderr=subprocess.DEVNULL)
    context = ssl.create_default_context(cafile=cert)
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        port = sock.getsockname()[1]
    host = f"127.0.0.1:{port}"

    def configure():
        (home / "config.json").write_text(json.dumps({
            "listen": host, "allow_remote": False,
            "tls": {"certificate": str(cert), "private_key": str(tls)}}))

    def upload_status():
        for _ in range(100):
            conn = http.client.HTTPSConnection(host, context=context, timeout=5)
            try:
                conn.request("GET", "/v1/upload", headers={
                    "Authorization": "Bearer " + token.read_text().strip(),
                    "Connection": "Upgrade", "Upgrade": "websocket",
                    "Sec-WebSocket-Version": "13",
                    "Sec-WebSocket-Key": base64.b64encode(os.urandom(16)).decode()})
                return conn.getresponse().status
            except ConnectionRefusedError:
                time.sleep(0.05)
            finally:
                conn.close()
        raise RuntimeError("TLS listener unavailable")

    cli("init")
    configure()
    cli("keygen", key)
    cli("pair", "desk", "--library", "demo", "--token-file", token)
    # Only the disposable server is interrupted. A stall preserves the TCP
    # connection but withholds replies beyond the client's read timeout.
    args = ["target/debug/examples/fixture", f"wss://{host}/v1/upload",
            root / "queue", token, cert, "--interrupt"]
    with subprocess.Popen(["target/debug/omni", "server"], env=env) as first:
        try:
            check(upload_status() == 101, "initial device rejected")
            with subprocess.Popen(args, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                                  env=env, text=True) as client:
                def checkpoint(expected):
                    check(select.select([client.stdout], [], [], 15)[0], "checkpoint timeout")
                    check(client.stdout.readline().strip() == expected, "unexpected queue state")

                try:
                    checkpoint("3 0 false")
                    if stall:
                        first.send_signal(signal.SIGSTOP)
                    else:
                        first.kill()
                        first.wait(timeout=10)
                    client.stdin.write("continue\n")
                    client.stdin.flush()
                    checkpoint("3 4800 true")

                    def finish():
                        check(upload_status() == 101, "server did not recover")
                        output, _ = client.communicate("continue\n", timeout=20)
                        check(client.returncode == 0, "interrupted upload failed")
                        return output

                    if stall:
                        first.send_signal(signal.SIGCONT)
                        report = finish()
                    else:
                        with service(env, "server"):
                            report = finish()
                finally:
                    if client.poll() is None:
                        client.kill()
        finally:
            if first.poll() is None:
                first.kill()
    match = re.fullmatch(r"acknowledged=12 pending=0 recording=([0-9a-f]{64})", report.strip())
    check(match, "incomplete upload")
    rec = match.group(1)
    print("PASS", "response timeout" if stall else "server crash",
          "five packets buffered, 12 acknowledged, zero pending")
    if stall:
        report = json.loads(cli("preview", "--library", "demo", rec))
        check((report["chunks"], report["pcm_bytes"]) == (12, 11520), "wrong replay range")
        return

    # Terminate the first checksum process after it reads its scoped range
    # but before it submits a result. Only a new lease may finish the job.
    with service(env, "server"):
        check(upload_status() == 101, "worker listener unavailable")
        spec = dict(library="demo", recording=rec, start=479, end=961,
                    operation="checksum", model="fixture-v1", config_digest="0" * 64)
        (root / "job").write_text(json.dumps(spec))
        cli("enqueue", root / "job")

        def lease(name, ttl):
            return cli("lease", "--library", "demo", "--operation", "checksum",
                       "--ttl", str(ttl), "--out", root / name)

        job = lease("old", 4)
        task = """import json, ssl, sys, time
from deploy.worker import checksum
checksum(sys.argv[1], ssl.create_default_context(cafile=sys.argv[2]),
         json.loads(sys.stdin.readline()), False)
print("read", flush=True)
time.sleep(30)
"""
        with subprocess.Popen([sys.executable, "-B", "-c", task, host, cert],
                              stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True) as child:
            try:
                child.stdin.write(json.dumps(json.loads((root / "old").read_text())) + "\n")
                child.stdin.flush()
                check(select.select([child.stdout], [], [], 10)[0], "worker stalled")
                check(child.stdout.readline().strip() == "read", "worker failed")
            finally:
                child.kill()
        time.sleep(4.1)
        check(lease("new", 60) == job, "wrong job reclaimed")
        worker = [sys.executable, "-B", "deploy/worker.py", "--host", host, "--ca", cert]
        subprocess.run([*worker, "--expect-denied"], input=(root / "old").read_bytes(),
                       check=True, timeout=15)
        subprocess.run(worker, input=(root / "new").read_bytes(), check=True, timeout=15)
    print("PASS worker termination, expired grant denied and job reclaimed")

    def playback(reader, restored=False):
        cli("add-reader", reader, "--library", "demo", "--out", root / reader)
        with service(env, "timeline") as proc:
            check(select.select([proc.stdout], [], [], 10)[0], "timeline startup timed out")
            url = urlsplit(proc.stdout.readline().strip())
            check(url.hostname == "127.0.0.1" and url.port, "unexpected timeline host")

            def post(path, data, bearer="", expected=200):
                conn = http.client.HTTPConnection(url.hostname, url.port, timeout=5)
                try:
                    conn.request("POST", "/api/" + path, json.dumps(data), {
                        "Content-Type": "application/json", "Authorization": "Bearer " + bearer})
                    res = conn.getresponse()
                    check(res.status == expected, f"{path} returned {res.status}")
                    return res.read()
                finally:
                    conn.close()

            def login(name, status):
                return post("login", {"id": name, "secret": (root / name).read_text().strip()},
                            expected=status)

            if restored:
                login("original", 401)
            session = json.loads(login(reader, 200))["token"]
            pcm = post(f"recordings/{rec}/play", {"start": 0, "end": 5760}, session)
            check(pcm == b"".join(bytes([n]) * 960 for n in range(12)), "PCM mismatch")
            if restored:
                cli("remove-reader", reader)
                post("recordings", {}, session, 404)

    playback("original")
    check(cli("archive", "--library", "demo", rec) == "Archived 12 chunks", "archive failed")
    cli("backup", root / "backup.db")
    with service(env, "server"):
        check(upload_status() == 101, "device unavailable before revocation")
        cli("revoke", "desk")
        check(upload_status() == 401, "revoked device accepted")
    cli("recovery-policy", root / "policy.db")
    home = root / "restored"
    env["OMNI_HOME"] = str(home)
    cli("restore", root / "backup.db", "--policy", root / "policy.db")
    configure()
    with service(env, "server"):
        check(upload_status() == 401, "restored device accepted")
    playback("replacement", restored=True)
    print("PASS: 11520 PCM bytes matched before archive and after restore, old access denied")


if __name__ == "__main__":
    os.umask(0o077)
    with tempfile.TemporaryDirectory() as folder:
        drill(Path(folder).resolve())
    with tempfile.TemporaryDirectory() as folder:
        drill(Path(folder).resolve(), stall=True)
