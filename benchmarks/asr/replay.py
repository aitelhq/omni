"""Real-time replay. Load one trusted adapter per process, never a microphone."""

import hashlib
import json
import os
from pathlib import Path
import resource
import sys
import time

import numpy as np


def replay(adapter, root, switch=False):
    for sample in json.loads((root / "manifest.json").read_text()):
        if switch and sample["group"] not in ("mixed", "warmup"):
            continue
        data = (root / (sample["sha256"] + ".pcm")).read_bytes()
        if hashlib.sha256(data).hexdigest() != sample["sha256"]:
            raise ValueError("Input checksum mismatch")
        audio = np.frombuffer(data, "<f4").copy()
        start = time.monotonic()
        first = None

        def observe(text):
            nonlocal first
            if first is None and text.strip().strip("\ufffd").strip():
                first = round(1000 * (time.monotonic() - start))

        def pace(end):
            time.sleep(max(0, start + min(end, len(audio)) / 16000 - time.monotonic()))

        text = adapter(audio, "switch" if switch else sample["group"], pace, observe)
        observe(text)
        elapsed = round(1000 * (time.monotonic() - start))
        print(
            json.dumps(
                dict(
                    sha256=sample["sha256"],
                    text=text,
                    first_ms=first,
                    total_ms=elapsed,
                    frames=len(audio),
                    rss=resource.getrusage(resource.RUSAGE_SELF).ru_maxrss,
                ),
                ensure_ascii=False,
            ),
            flush=True,
        )


if __name__ == "__main__":
    os.environ["HF_HUB_OFFLINE"] = "1"
    if sys.argv[1] == "kanana":
        from kanana import load
    elif sys.argv[1] == "nemotron":
        from nemotron import load
    else:
        raise SystemExit("Use kanana or nemotron")
    if sys.argv[4:] not in ([], ["--switch"]):
        raise SystemExit("Optional flag: --switch")
    replay(load(Path(sys.argv[3]).resolve()), Path(sys.argv[2]), bool(sys.argv[4:]))
