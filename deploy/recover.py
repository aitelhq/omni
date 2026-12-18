"""Plan operator-controlled Nemotron recovery. No grants, keys or text in stdout."""

import argparse
import json
from pathlib import Path
import subprocess
import tempfile

from .asr.__main__ import CAPS as ASR, configuration
from .diarization.__main__ import CAPS as DIAR, DIGEST, pass_digest
from .packs import compatible
from .reconcile import uncovered


def plan(snapshot, languages=None, pack=None):
    """Return enqueue manifests or existing jobs to redispatch after lease expiry."""
    if not snapshot["audio_available"]:
        return []
    op = "transcribe" if languages else "diarize"
    model = (ASR if languages else DIAR)["model"]
    if pack:
        model = compatible("asr" if languages else "diarization", pack).model
    jobs = [j for j in snapshot["jobs"] if j["operation"] == op]
    done = [j for j in jobs if j["result"]]
    remaining = list(
        uncovered(
            snapshot["committed"],
            [(j["result"]["start"], j["result"]["end"]) for j in done],
        )
    )
    if not remaining:
        return []
    if any(j["state"] == "leased" for j in jobs):
        raise ValueError("Wait for live leases to finish or expire before recovery")
    generation = None
    if languages:
        digest = configuration(languages)[1]
    else:
        # Speaker slots require replay from zero after a partial commit.
        if len(snapshot["committed"]) != 1 or snapshot["committed"][0][0] != 0:
            raise ValueError(
                "Cannot recover speaker identities across missing source audio"
            )
        remaining = snapshot["committed"]
        generation = done[-1]["id"] if done else None
        digest = pass_digest(DIGEST, generation)
    max_frames = min(
        4194304 // (2 * snapshot["channels"]), 30 * snapshot["sample_rate_hz"]
    )
    existing = [
        j
        for j in jobs
        if j["state"] in ("expired", "queued")
        and j["model"] == model
        and j["config_digest"] == digest
    ]
    spans = []
    for j in existing:
        a, b = j["start"], j["end"]
        if any(left <= a and b <= right for left, right in remaining):
            spans.append((a, b, j["id"]))
            remaining = list(uncovered(remaining, [(a, b)]))
    for a, b in remaining:
        while a < b:
            end = min(b, a + max_frames)
            spans.append((a, end, None))
            a = end
    return [
        dict(
            id=job_id,
            generation=generation,
            job=dict(
                library=snapshot["library"],
                recording=snapshot["recording"],
                start=start,
                end=end,
                operation=op,
                model=model,
                config_digest=digest,
            ),
        )
        for start, end, job_id in sorted(spans)
    ]


def enqueue(items, cli):
    with tempfile.TemporaryDirectory() as tmp:
        path = Path(tmp) / "job.json"
        for item in items:
            if not item["id"]:
                path.write_text(json.dumps(item["job"]))
                item["id"] = cli("enqueue", path)
    return items


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--omni", default="omni")
    parser.add_argument("--library", required=True)
    parser.add_argument("recording")
    parser.add_argument("--enqueue", action="store_true")
    parser.add_argument("--pack", help="Active catalog key on the target worker")
    selector = parser.add_mutually_exclusive_group(required=True)
    selector.add_argument("--asr", nargs="+", choices=["ko", "en"])
    selector.add_argument("--speakers", action="store_true")
    args = parser.parse_args()

    def cli(*cmd):
        return subprocess.check_output([args.omni, *cmd], text=True).strip()

    snapshot = json.loads(cli("listening", "--library", args.library, args.recording))
    items = plan(snapshot, args.asr, args.pack)
    if args.enqueue:
        enqueue(items, cli)
    print(json.dumps(items))


if __name__ == "__main__":
    main()
