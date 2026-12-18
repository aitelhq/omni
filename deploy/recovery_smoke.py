"""Kill a real ASR process mid-hypothesis while a recording stays open."""

from concurrent.futures import ThreadPoolExecutor
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import time

from .asr.__main__ import CAPS as ASR
from .diarization.__main__ import CAPS as DIAR
from .diarization.benchmark import fixtures
from .reconcile import project, ingest
from .recover import plan, enqueue
from .test_server import recording
from .worker import request


def exercise(root, pcm):
    def snapshot(cli, rec):
        return json.loads(cli("listening", "--library", "demo", rec))

    def dispatch(cli, items, ttl=120):
        grants = []
        for item in items:
            speech = item["job"]["operation"] == "transcribe"
            manifest = dict(
                job_id=item["id"],
                library="demo",
                mode="live",
                hardware=["metal"],
                languages=["en"] if speech else [],
                adapters=[ASR if speech else DIAR],
            )
            p = root / "request.json"
            p.write_text(json.dumps(manifest))
            out = root / os.urandom(12).hex()
            cli("dispatch", p, "--out", out, "--ttl", str(ttl))
            grants.append(json.loads(out.read_text()))
        return grants

    def worker(host, ca, grants, generation=None):
        if grants[0]["job"]["operation"] == "transcribe":
            args = [
                "deploy.asr",
                "--bridge",
                os.environ["BRIDGE"],
                "--model",
                os.getenv("ASR_MODEL"),
            ]
        else:
            args = [
                "deploy.diarization",
                "--library",
                os.environ["LIB"],
                "--model",
                os.getenv("MODEL"),
            ]
        if os.getenv("OMNI_PACKS"):
            args[-2:] = ["--packs", os.environ["OMNI_PACKS"]]
        if generation:
            args.extend(["--generation", generation])
        proc = subprocess.Popen(
            [sys.executable, "-B", "-m", *args, "--host", host, "--ca", ca],
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            text=True,
        )
        proc.stdin.write("".join(json.dumps(g) + "\n" for g in grants))
        proc.stdin.close()
        return proc

    def complete(host, ca, grants, generation=None):
        with worker(host, ca, grants, generation) as proc:
            rows = list(map(json.loads, proc.stdout))
            assert proc.wait(timeout=20) == 0 and rows[-1]["final"]
            return rows

    stale = {}
    acks = []
    futures = []
    kill_times = []

    def interrupt(cli, host, ca, context, rec, ranges):
        if len(ranges) != 1:
            return
        first = enqueue(plan(snapshot(cli, rec), ["en"]), cli)
        grants = dispatch(cli, first, ttl=15)
        futures.append(pool.submit(stop_worker, cli, host, ca, context, rec, grants))

    def stop_worker(cli, host, ca, context, rec, grants):
        with worker(host, ca, grants) as proc:
            kill_times.append(time.monotonic())
            try:
                line = proc.stdout.readline()
            finally:
                proc.kill()
                proc.wait(timeout=10)
                kill_times.append(time.monotonic())
        event = json.loads(line)
        assert not event["final"] and event["text"] and proc.returncode < 0
        grant = grants[0]
        assert request(host, context, grant, "GET")[0] == 200
        live = snapshot(cli, rec)
        ingest(live, stale, event)
        assert project(live, stale)["segments"][0]["text"] == event["text"]
        print("Killed GPU ASR before commit at frame", event["end"], flush=True)

    with (
        ThreadPoolExecutor(max_workers=1) as pool,
        recording(
            root,
            [pcm[:960000], pcm[960000:]],
            16000,
            1,
            after_clip=interrupt,
            paced_acks=acks,
        ) as (cli, host, ca, context, rec, ranges),
    ):
        futures[0].result(timeout=10)
        assert len(acks) == 300 and acks[-1] > kill_times[1]
        assert any(kill_times[0] < t < kill_times[1] for t in acks)
        print(
            "Contiguous ACKs",
            len(acks),
            "max interval ms",
            round(max(b - a for a, b in zip(acks, acks[1:])) * 1000),
        )
        state = snapshot(cli, rec)
        assert state["committed"] == [[0, len(pcm) // 2]]
        assert not project(state, {})["segments"]
        print("Same upload acknowledged", len(pcm) // 2, "frames", flush=True)
        for _ in range(35):
            if state["jobs"][0]["state"] == "expired":
                break
            time.sleep(0.5)
            state = snapshot(cli, rec)
        assert not project(state, stale)["segments"]
        work = enqueue(plan(state, ["en"]), cli)
        assert len(work) == 2 and work[0]["id"] == state["jobs"][0]["id"]
        for i, grant in enumerate(dispatch(cli, work)):
            assert grant["attempt"] == 2 - i
            complete(host, ca, [grant])
        state = snapshot(cli, rec)
        before = project(state, stale)
        assert not plan(state, ["en"]) and len(before["segments"]) == 2
        assert not any(s["speakers"] for s in before["segments"])
        # Simulate a previous diarizer stopping after its first durable submission.
        prefix = enqueue(plan(state)[:1], cli)
        previous = dispatch(cli, prefix)[0]
        result = dict(
            library="demo",
            recording=rec,
            start=0,
            end=480000,
            output=dict(type="turns", turns=[]),
        )
        assert request(host, context, previous, "POST", json.dumps(result))[0] == 204
        jobs = enqueue(plan(snapshot(cli, rec)), cli)
        assert jobs[0]["generation"] == previous["id"]
        assert len(jobs) == 2
        grants = dispatch(cli, jobs)
        live = snapshot(cli, rec)
        updates = complete(host, ca, grants, jobs[0]["generation"])
        events = {}
        for e in updates[:-1]:
            ingest(live, events, e)
        assert project(live, events)["turns"]

        def text(view):
            return [(s["id"], s["text"]) for s in view["segments"]]

        assert text(before) == text(project(live, events))
        after = project(snapshot(cli, rec), events)
        assert text(before) == text(after)
        assert all(not v for v in after["missing"].values()) and not after["pending"]
        assert all(s["speakers"] for s in after["segments"])
        assert any(
            len(w["speakers"]) > 1 for s in after["segments"] for w in s["words"]
        )
        result = subprocess.check_output(
            [
                sys.executable,
                "-B",
                "-m",
                "deploy.reconcile",
                "--omni",
                "target/debug/omni",
                "--library",
                "demo",
                rec,
            ],
            env=dict(
                os.environ,
                OMNI_HOME=str(root / "home"),
                OMNI_KEY_FILE=str(root / "key"),
            ),
        )
        assert json.loads(result) == after
        print(
            "Recovered both ranges,",
            len(updates) - 1,
            "speaker revisions,",
            sum(len(s["words"]) for s in after["segments"]),
            "timed words",
        )


if __name__ == "__main__":
    for name, x, _ in fixtures(sys.argv[1]):
        if name.startswith("ES2004c"):
            with tempfile.TemporaryDirectory() as tmp:
                exercise(Path(tmp), (x * 32768).astype("<i2").tobytes())
            break
    else:
        raise RuntimeError("Missing AMI meeting")
