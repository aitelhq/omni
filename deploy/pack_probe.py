"""Run a candidate on one second of silence without a grant or recording."""

from pathlib import Path
import sys


def probe(worker, runtime, weights):
    import numpy as np
    import soxr

    block = soxr.resample(np.zeros(48000, dtype=np.float32), 48000, 16000)
    if worker == "asr":
        from .asr.native import decode

        list(decode(runtime, weights, "auto", [block]))
    elif worker == "diarization":
        from .diarization.native import stream

        with stream(runtime, weights, baseline=True) as update:
            update(block)
            update(None)
    else:
        raise ValueError("Unknown worker")


if __name__ == "__main__":
    probe(sys.argv[1], Path(sys.argv[2]), Path(sys.argv[3]))
