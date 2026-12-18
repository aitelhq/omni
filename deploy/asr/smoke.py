"""Optional Apple Silicon integration test using the FLEURS benchmark cache."""

import hashlib
import json
import os
from pathlib import Path
import signal
import socket
import ssl
import subprocess
import sys
import tempfile
import time

import numpy as np
import soxr
from websockets.sync.client import connect

from deploy.worker import request
from .__main__ import CAPS, configuration
from .timeline import transcribe, timeline
from .native import decode

RATE = 44100
GAP = 12347


def fixture(root, group):
    manifest = json.loads((root / "manifest.json").read_text())
    sample = next(e for e in manifest if e["group"] == group)
    data = (root / (sample["sha256"] + ".pcm")).read_bytes()
    assert hashlib.sha256(data).hexdigest() == sample["sha256"]
    mono = soxr.resample(np.frombuffer(data, "<f4"), 16000, RATE)
    return np.repeat((mono * 32768).clip(-32768, 32767).astype("<i2"), 2).tobytes()


def exercise(root, clips):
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
                sample_rate_hz=RATE,
                channels=2,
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
                            sample_rate_hz=RATE,
                            channels=2,
                            sequence=seq,
                            start_sample=offset,
                            sample_count=len(part) // 4,
                            payload_bytes=len(part),
                        )
                    ).encode()
                    ws.send(len(header).to_bytes(4, "big") + header + part)
                    assert "ack" in json.loads(ws.recv(timeout=5))
                    offset += len(part) // 4
                    seq += 1
                ranges.append((start, offset))
                offset += GAP
                seq += 1
        spec = root / "spec.json"
        base = dict(
            library="demo", recording=rec, operation="transcribe", model=CAPS["model"]
        )
        spec.write_text(
            json.dumps(dict(**base, start=0, end=ranges[-1][1], config_digest="0" * 64))
        )
        try:
            cli("enqueue", spec)
        except subprocess.CalledProcessError:
            pass
        else:
            raise AssertionError("Server accepted a gap")
        history = []
        for (start, end), lang, pcm in zip(ranges, ["ko", "en"], clips, strict=True):
            locale, digest = configuration([lang])
            spec.write_text(
                json.dumps(dict(**base, start=start, end=end, config_digest=digest))
            )
            job = cli("enqueue", spec)
            spec.write_text(
                json.dumps(
                    dict(
                        library="demo",
                        job_id=job,
                        mode="live",
                        languages=[lang],
                        hardware=["metal"],
                        adapters=[CAPS],
                    )
                )
            )
            grant = root / lang
            cli("dispatch", spec, "--out", grant)
            result = subprocess.check_output(
                [
                    sys.executable,
                    "-B",
                    "-m",
                    "deploy.asr",
                    "--bridge",
                    os.environ["BRIDGE"],
                    "--model",
                    os.environ["MODEL"],
                    "--host",
                    host,
                    "--ca",
                    ca,
                ],
                input=grant.read_bytes(),
            )
            events = list(map(json.loads, result.splitlines()))
            assert len(events) > 1
            for i, e in enumerate(events, 1):
                assert (
                    e["job_id"] == job
                    and e["start"] == start
                    and start < e["end"] <= end
                )
                assert e["revision"] == i and e["final"] == (i == len(events))
            history.extend(events)
            final = events[-1]
            assert final["end"] == end and final["text"] and final["words"]
            assert all(start <= w["start"] < w["end"] <= end for w in final["words"])
            assert (
                request(host, context, json.loads(grant.read_bytes()), "GET")[0] == 403
            )

            def decoder(chunks):
                return decode(os.environ["BRIDGE"], os.environ["MODEL"], locale, chunks)

            split = (end - start) // 2
            windows = [
                (start, pcm[: 4 * split]),
                (start, pcm[: 4 * split]),
                (start + split - 1234, pcm[4 * (split - 1234) :]),
            ]
            replay = list(transcribe(windows, RATE, 2, decoder))
            assert all(
                all(e[k] == v for k, v in r.items())
                for e, r in zip(events, replay, strict=True)
            )
            spec.write_text(
                json.dumps(
                    dict(
                        library="demo",
                        recording=rec,
                        start=start,
                        end=end,
                        operation="checksum",
                        model="fixture-v1",
                        config_digest="0" * 64,
                    )
                )
            )
            cli("enqueue", spec)
            check = root / (lang + "-check")
            cli("lease", "--library", "demo", "--operation", "checksum", "--out", check)
            assert request(host, context, json.loads(check.read_bytes()), "GET") == (
                200,
                pcm,
            )
            print(
                lang,
                start,
                end,
                len(events) - 1,
                "partials",
                len(final["words"]),
                "words, replay and source verified",
            )
        view = timeline(history + history)
        assert view["gaps"] == [dict(start=ranges[0][1], end=ranges[1][0])]
        assert view["words"] == [w for e in history if e["final"] for w in e["words"]]
    finally:
        if proc.poll() is None:
            proc.send_signal(signal.SIGINT)
            proc.wait(timeout=10)


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as temp:
        exercise(
            Path(temp), [fixture(Path(sys.argv[1]), lang) for lang in ("ko", "en")]
        )
