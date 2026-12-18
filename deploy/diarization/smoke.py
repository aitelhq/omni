"""Two grants, one meeting. Exercise TLS, artifact storage and process isolation."""

import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile

from deploy.test_server import recording
from deploy.worker import request
from .benchmark import fixtures
from .__main__ import CAPS, DIGEST, crop
from .native import stream


def exercise(root, raw):
    split = 2 * 481337
    clips = [raw[:split], raw[split:]]
    with recording(root, clips, 16000, 1) as (cli, host, ca, context, rec, ranges):
        grants = []
        spec = root / "job.json"
        for start, end in ranges:
            spec.write_text(
                json.dumps(
                    dict(
                        library="demo",
                        recording=rec,
                        start=start,
                        end=end,
                        operation="diarize",
                        model=CAPS["model"],
                        config_digest=DIGEST,
                    )
                )
            )
            job = cli("enqueue", spec)
            spec.write_text(
                json.dumps(
                    dict(
                        library="demo",
                        job_id=job,
                        mode="live",
                        languages=[],
                        hardware=["metal"],
                        adapters=[CAPS],
                    )
                )
            )
            grant = root / job
            cli("dispatch", spec, "--out", grant)
            grants.append(json.loads(grant.read_bytes()))
        private = root / "worker"
        private.mkdir()
        env = {
            k: os.environ[k] for k in ("PATH", "DYLD_LIBRARY_PATH") if k in os.environ
        }
        env.update(HOME=str(private), TMPDIR=str(private), PYTHONPATH=str(Path.cwd()))
        result = subprocess.check_output(
            [
                sys.executable,
                "-B",
                "-m",
                "deploy.diarization",
                "--model",
                os.environ["MODEL"],
                "--library",
                os.environ["LIB"],
                "--host",
                host,
                "--ca",
                ca,
            ],
            input="".join(json.dumps(g) + "\n" for g in grants),
            text=True,
            cwd=private,
            env=env,
        )
        events = list(map(json.loads, result.splitlines()))
        for i, event in enumerate(events, 1):
            assert (
                event["recording"] == rec
                and event["revision"] == i
                and event["final"] == (i == len(events))
            )
            assert all(
                set(t) == {"start", "end", "speaker"}
                and 1 <= t["speaker"] <= 8
                and 0 <= t["start"] < t["end"] <= event["end"]
                for t in event["turns"]
            )
        turns = events[-1]["turns"]
        assert len(events) > 1 and events[-1]["end"] == len(raw) // 2
        assert any(
            a["speaker"] != b["speaker"]
            and a["start"] < b["end"]
            and b["start"] < a["end"]
            for a in turns
            for b in turns
        )
        assert not list(private.rglob("*"))
        # Replaying as a single input must preserve every slot and boundary.
        import numpy as np

        mono = np.frombuffer(raw, "<i2").astype(np.float32) / 32768
        with stream(os.environ["LIB"], os.environ["MODEL"], baseline=True) as update:
            for offset in range(0, len(mono), 2560):
                update(mono[offset : offset + 2560])
            assert turns == crop(update(None), 16000, 0, len(mono))
        for grant in grants:
            assert request(host, context, grant, "GET")[0] == 403
        report = json.loads(cli("preview", "--library", "demo", rec))
        assert report["artifacts"] == 2 and report["index_entries"] == 0
        print(
            len(events) - 1,
            "updates,",
            len(turns),
            "turns, overlap, two artifacts, no worker files",
        )


if __name__ == "__main__":
    for name, x, _ in fixtures(sys.argv[1]):
        if name.startswith("ES2004c"):
            with tempfile.TemporaryDirectory() as root:
                exercise(Path(root), (x * 32768).astype("<i2").tobytes())
            break
    else:
        raise RuntimeError("Missing AMI meeting")
