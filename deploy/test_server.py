"""Temporary loopback TLS server shared by optional model checks."""

from contextlib import contextmanager
import json
import os
import signal
import socket
import ssl
import subprocess
import time
from websockets.sync.client import connect


@contextmanager
def recording(root, clips, rate, channels, gap=0):
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        host = "127.0.0.1:" + str(sock.getsockname()[1])
    home = root / "home"
    key = root / "key"
    token = root / "token"
    ca = root / "ca.pem"
    tls = root / "tls.pem"
    env = dict(os.environ, OMNI_HOME=str(home), OMNI_KEY_FILE=str(key))

    def cli(*args):
        return subprocess.check_output(
            ["target/debug/omni", *args], env=env, text=True
        ).strip()

    subprocess.run(
        [
            "openssl",
            "req",
            "-x509",
            "-newkey",
            "rsa:2048",
            "-nodes",
            "-days",
            "1",
            "-subj",
            "/CN=localhost",
            "-addext",
            "subjectAltName=IP:127.0.0.1",
            "-addext",
            "basicConstraints=critical,CA:FALSE",
            "-keyout",
            tls,
            "-out",
            ca,
        ],
        check=True,
        stderr=subprocess.DEVNULL,
    )
    cli("init")
    cli("keygen", key)
    cli("pair", "test", "--library", "demo", "--token-file", token)
    (home / "config.json").write_text(
        json.dumps(
            dict(listen=host, tls=dict(certificate=str(ca), private_key=str(tls)))
        )
    )
    context = ssl.create_default_context(cafile=ca)
    proc = subprocess.Popen(["target/debug/omni", "server"], env=env)
    try:
        for _ in range(100):
            try:
                ws = connect(
                    "wss://" + host + "/v1/upload",
                    ssl=context,
                    proxy=None,
                    additional_headers={
                        "Authorization": "Bearer " + token.read_text().strip()
                    },
                )
                break
            except ConnectionRefusedError:
                time.sleep(0.05)
        else:
            raise RuntimeError("Server startup failed")
        ranges = []
        with ws:
            fmt = dict(
                version=1,
                encoding="s16le",
                sample_rate_hz=rate,
                channels=channels,
                max_payload_bytes=96000,
            )
            ws.send(json.dumps(dict(format=fmt, conversion="none", resume=None)))
            session = json.loads(ws.recv(timeout=5))["session"]
            rec = session["recording_id"]
            seq = offset = 0
            for clip in clips:
                start = offset
                for i in range(0, len(clip), 96000):
                    part = clip[i : i + 96000]
                    header = json.dumps(
                        dict(
                            version=1,
                            recording_id=rec,
                            stream_id=session["stream_id"],
                            media_type="audio/pcm",
                            encoding="s16le",
                            sample_rate_hz=rate,
                            channels=channels,
                            sequence=seq,
                            start_sample=offset,
                            sample_count=len(part) // (2 * channels),
                            payload_bytes=len(part),
                        )
                    ).encode()
                    ws.send(len(header).to_bytes(4, "big") + header + part)
                    assert "ack" in json.loads(ws.recv(timeout=5))
                    offset += len(part) // (2 * channels)
                    seq += 1
                ranges.append((start, offset))
                offset += gap
                seq += bool(gap)
        yield cli, host, ca, context, rec, ranges
    finally:
        if proc.poll() is None:
            proc.send_signal(signal.SIGINT)
            proc.wait(timeout=10)
