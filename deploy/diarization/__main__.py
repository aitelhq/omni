"""One recording per process. Only numeric local slots and source ranges leave the worker."""

import argparse
import hashlib
import json
from pathlib import Path
import ssl
import sys

from deploy.packs import DIAR, active
from deploy.worker import request, require
from .native import stream

SHA = DIAR.sha256
MODEL = DIAR.model
DIGEST = hashlib.sha256(
    b"speaker.v1/v3-streaming/mono-soxr-hq/16000/160ms/library-defaults"
).hexdigest()
RESPONSIVE = hashlib.sha256(
    b"speaker.v1/v3-streaming/mono-soxr-hq/16000/160ms/0.4-0.3-0.1-0.1-0.15-0.12"
).hexdigest()
CAPS = dict(
    version=1,
    id="sortformer-metal",
    operation="diarize",
    model=MODEL,
    input="audio/pcm;s16le",
    output="speaker.v1",
    hardware="metal",
    languages=[],
    modes=["live", "backfill"],
)


def pass_digest(base, generation):
    if not generation:
        return base
    require(len(generation) == 64 and all(c in "0123456789abcdef" for c in generation))
    return hashlib.sha256(f"{base}/replay/{generation}".encode()).hexdigest()


def validate(grants, generation=None, pack=DIAR):
    require(bool(grants))
    cursor = 0
    identity = None
    for grant in grants:
        job = grant["job"]
        selected = grant["dispatch"]
        rate, channels = grant["sample_rate_hz"], grant["channels"]
        require(
            job["operation"] == "diarize"
            and job["model"] == pack.model
            and job["config_digest"]
            in (pass_digest(DIGEST, generation), pass_digest(RESPONSIVE, generation))
            and job["config_digest"] == grants[0]["job"]["config_digest"]
        )
        require(
            selected["mode"] in CAPS["modes"]
            and selected
            == dict(
                version=1,
                adapter=CAPS["id"],
                languages=[],
                output="speaker.v1",
                hardware="metal",
                mode=selected["mode"],
            )
        )
        require(
            grant["encoding"] == "s16le"
            and 8000 <= rate <= 384000
            and 1 <= channels <= 32
        )
        key = (job["library"], job["recording"], rate, channels, selected["mode"])
        identity = identity or key
        require(
            key == identity
            and job["start"] == cursor
            and 0 < (job["end"] - cursor) * 2 * channels <= 4194304
        )
        cursor = job["end"]
    return identity


def crop(segments, rate, start, end):
    turns = []
    for a, b, speaker in segments:
        left, right = max(start, round(a * rate)), min(end, round(b * rate))
        if left < right:
            require(1 <= speaker <= 8)
            turns.append(dict(start=left, end=right, speaker=speaker))
    return turns


def blocks(grants, fetch, rate, channels):
    import numpy as np
    import soxr

    converter = (
        soxr.ResampleStream(rate, 16000, 1, dtype="float32", quality="HQ")
        if rate != 16000
        else None
    )
    tail = np.empty(0, dtype=np.float32)
    for i, grant in enumerate(grants):
        job = grant["job"]
        status, raw = fetch(grant)
        require(
            status == 200 and len(raw) == (job["end"] - job["start"]) * channels * 2
        )
        x = np.frombuffer(raw, "<i2").reshape(-1, channels).mean(
            axis=1, dtype=np.float32
        ) / np.float32(32768)
        if converter:
            x = converter.resample_chunk(x, last=i + 1 == len(grants))
        x = np.concatenate((tail, x))
        stop = len(x) // 2560 * 2560
        for pos in range(0, stop, 2560):
            yield x[pos : pos + 2560]
        tail = x[stop:].copy()
    if len(tail):
        yield tail


def run(args, grants, pack=DIAR):
    generation = getattr(args, "generation", None)
    library, recording, rate, channels, mode = validate(grants, generation, pack)
    with args.model.open("rb") as f:
        require(hashlib.file_digest(f, "sha256").hexdigest() == pack.sha256)
    context = ssl.create_default_context(cafile=args.ca)
    total = grants[-1]["job"]["end"]
    source = dict(library=library, recording=recording)
    revision = 0

    def emit(turns, end, final):
        nonlocal revision
        revision += 1
        print(
            json.dumps(
                dict(
                    **source,
                    schema="speaker.v1",
                    jobs=[[g["id"], g.get("attempt", 1)] for g in grants],
                    version=1,
                    sample_rate_hz=rate,
                    start=0,
                    end=end,
                    revision=revision,
                    final=final,
                    turns=turns,
                )
            ),
            flush=True,
        )

    def fetch(grant):
        return request(args.host, context, grant, "GET")

    baseline = grants[0]["job"]["config_digest"] == pass_digest(DIGEST, generation)
    with stream(args.library.resolve(), args.model, baseline=baseline) as update:
        previous = []
        frames = 0
        for block in blocks(grants, fetch, rate, channels):
            frames += len(block)
            segments = update(block)
            if mode == "live" and segments != previous:
                end = min(total, (frames * rate + 8000) // 16000)
                emit(crop(segments, rate, 0, end), end, False)
                previous = segments
        segments = update(None)
    for grant in grants:
        job = grant["job"]
        start, end = job["start"], job["end"]
        output = dict(type="turns", turns=crop(segments, rate, start, end))
        body = json.dumps(
            dict(**source, start=start, end=end, output=output), separators=(",", ":")
        ).encode()
        require(
            len(body) <= 65536
            and request(args.host, context, grant, "POST", body)[0] == 204
        )
    emit(crop(segments, rate, 0, total), total, True)


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--generation")
    parser.add_argument("--describe", action="store_true")
    parser.add_argument("--digest", choices=["standard", "responsive"])
    parser.add_argument(
        "--library", type=Path, help="Trusted local NeMo-Speech.cpp shared library"
    )
    weights = parser.add_mutually_exclusive_group()
    weights.add_argument("--model", type=Path)
    weights.add_argument("--packs", type=Path)
    parser.add_argument("--host", default="127.0.0.1:8787")
    parser.add_argument("--ca")
    args = parser.parse_args()
    pack = DIAR
    if args.packs:
        pack, args.model = active(args.packs, "diarization")
    if args.describe:
        print(json.dumps(dict(CAPS, model=pack.model)))
    elif args.digest:
        print(
            pass_digest(
                DIGEST if args.digest == "standard" else RESPONSIVE, args.generation
            )
        )
    else:
        require(args.ca and args.model and args.library)
        run(args, [json.loads(line) for line in sys.stdin if line.strip()], pack)


if __name__ == "__main__":
    try:
        main()
    except Exception:
        sys.exit(
            "Diarization failed. Check recording continuity, model, TLS and grant validity."
        )
