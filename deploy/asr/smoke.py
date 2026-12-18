"""Optional Apple Silicon integration test using the FLEURS benchmark cache."""

import hashlib
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile

import numpy as np
import soxr
from deploy.test_server import recording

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
    with recording(root, clips, RATE, 2, GAP) as (cli, host, ca, context, rec, ranges):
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


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as temp:
        exercise(
            Path(temp), [fixture(Path(sys.argv[1]), lang) for lang in ("ko", "en")]
        )
