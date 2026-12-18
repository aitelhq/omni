"""Replay annotated AMI SDM test meetings, one minute each."""

import hashlib
import io
import json
import sys
import time

from .metrics import summarize
from .native import stream

SHA = "36f277c695a47e4f28b8f73060df611d89fa32deb0a095aca79330eb5d58249c"


def fixtures(path, limit=3):
    import pyarrow.parquet as pq
    import soundfile as sf
    import numpy as np

    with open(path, "rb") as f:
        if hashlib.file_digest(f, "sha256").hexdigest() != SHA:
            raise ValueError("Unexpected AMI fixture")
    for i, batch in enumerate(pq.ParquetFile(path).iter_batches(1)):
        if i == limit:
            break
        row = batch.to_pylist()[0]
        with sf.SoundFile(io.BytesIO(row["audio"]["bytes"])) as audio:
            assert audio.samplerate == 16000 and audio.channels == 1
            audio.seek(60 * 16000)
            pcm = audio.read(60 * 16000, dtype="int16")
        assert len(pcm) == 960000
        labels = {}
        ref = []
        for a, b, s in zip(
            row["timestamps_start"], row["timestamps_end"], row["speakers"], strict=True
        ):
            if a < 120 and b > 60:
                ref.append(
                    (
                        max(0, a - 60),
                        min(60, b - 60),
                        labels.setdefault(s, len(labels) + 1),
                    )
                )
        yield row["audio"]["path"], pcm.astype(np.float32) / 32768, ref


def measure(library, weights, pcm, baseline=False):
    history = []
    with stream(library, weights, baseline=baseline) as update:
        origin = time.monotonic()
        for offset in range(0, len(pcm), 2560):
            block = pcm[offset : offset + 2560]
            time.sleep(
                max(0, origin + (offset + len(block)) / 16000 - time.monotonic())
            )
            turns = update(block)
            if not history or history[-1][1] != turns:
                history.append((time.monotonic() - origin, turns))
        turns = update(None)
        history.append((time.monotonic() - origin, turns))
    return history


def evaluate(path, library, model, baseline=False):
    for name, pcm, ref in fixtures(path, 6):
        yield name, ref, measure(library, model, pcm, baseline)


if __name__ == "__main__":
    from .__main__ import SHA as weights_hash

    _, path, library, model = sys.argv
    with open(model, "rb") as weights:
        if hashlib.file_digest(weights, "sha256").hexdigest() != weights_hash:
            raise ValueError("Unexpected model")
    first = list(evaluate(path, library, model, True))
    revised = list(evaluate(path, library, model))
    print(
        json.dumps(
            {"standard": summarize(first), "responsive": summarize(revised)}, indent=2
        )
    )
