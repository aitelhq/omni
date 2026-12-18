"""Isolated one-shot TitaNet adapter. Only the parent process consumes stdout."""

import hashlib
import sys
from pathlib import Path


def clean(pcm, rate, channels):
    import numpy as np
    import soxr
    import webrtcvad

    samples = (
        np.frombuffer(pcm, dtype="<i2").reshape(-1, channels).astype(np.float32) / 32768
    )
    if not 3 * rate <= len(samples) <= 12 * rate:
        raise ValueError("duration")
    if np.mean(np.abs(samples) >= 0.99) >= 0.005:
        raise ValueError("clipping")
    mono = samples.mean(axis=1)
    mono -= mono.mean()
    audio = soxr.resample(mono, rate, 16000, quality="HQ")
    if np.mean(audio**2) < 1e-4:
        raise ValueError("low signal")
    # Reject near-stationary energy, including sustained tones and broadband noise.
    windows = audio[: len(audio) // 320 * 320].reshape(-1, 320)
    power = np.mean(windows**2, axis=1)
    low, high = np.percentile(power, [10, 90])
    if high < 4 * low:
        raise ValueError("low dynamics")
    frames = (audio.clip(-1, 1) * 32767).astype("<i2").tobytes()
    vad = webrtcvad.Vad(2)
    count = len(frames) // 640
    speech = sum(
        vad.is_speech(frames[i * 640 : (i + 1) * 640], 16000) for i in range(count)
    )
    if speech < 100 or speech / count < 0.6:
        raise ValueError("insufficient speech")
    return audio


def extract(model, digest, audio):
    import numpy as np
    import sherpa_onnx as sherpa

    with model.open("rb") as data:
        if hashlib.file_digest(data, "sha256").hexdigest() != digest:
            raise ValueError("model checksum")
    cfg = sherpa.SpeakerEmbeddingExtractorConfig(
        model=str(model), num_threads=1, provider="cpu"
    )
    engine = sherpa.SpeakerEmbeddingExtractor(cfg)
    stream = engine.create_stream()
    stream.accept_waveform(16000, audio)
    stream.input_finished()
    if engine.dim != 192 or not engine.is_ready(stream):
        raise ValueError("incompatible model or input")
    vector = np.asarray(engine.compute(stream), dtype=np.float32)
    norm = np.linalg.norm(vector)
    if not np.isfinite(norm) or norm <= 0:
        raise ValueError("invalid vector")
    return (vector / norm).astype("<f4").tobytes()


if __name__ == "__main__":
    from importlib.metadata import version

    requirements, model, digest, rate, channels = sys.argv[1:]
    for pin in requirements.splitlines():
        package, expected = pin.split("==")
        if version(package) != expected:
            sys.exit(2)
    try:
        audio = clean(sys.stdin.buffer.read(4194305), int(rate), int(channels))
    except ValueError:
        sys.exit(3)
    sys.stdout.buffer.write(extract(Path(model), digest, audio))
