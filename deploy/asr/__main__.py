"""Local ASR over bounded durable PCM. Only the server can accept a final revision."""

import argparse
import hashlib
import json
import ssl
import sys
from pathlib import Path

from deploy.packs import ASR, active
from deploy.worker import request, require
from .native import decode
from .timeline import transcribe, timeline

MODEL = ASR.model
SHA = ASR.sha256
CAPS = dict(
    version=1,
    id="nemotron-metal",
    operation="transcribe",
    model=MODEL,
    input="audio/pcm;s16le",
    output="transcript.v1",
    hardware="metal",
    languages=list(ASR.languages),
    modes=["live", "backfill"],
)


def configuration(languages):
    require(
        languages
        and len(set(languages)) == len(languages)
        and set(languages) <= set(CAPS["languages"])
    )
    language = (
        "auto" if len(languages) == 2 else {"ko": "ko-KR", "en": "en-US"}[languages[0]]
    )
    digest = hashlib.sha256(
        f"transcript.v1/mono-soxr-hq/16000/ctx1/{language}".encode()
    ).hexdigest()
    return language, digest


def run(args, grant, pack=ASR):
    job = grant["job"]
    selected = grant["dispatch"]
    language, digest = configuration(selected["languages"])
    require(
        job["model"] == pack.model
        and job["config_digest"] == digest
        and job["operation"] == "transcribe"
    )
    require(
        selected["version"] == 1
        and selected["adapter"] == CAPS["id"]
        and selected["mode"] in CAPS["modes"]
        and selected["hardware"] == "metal"
        and selected["output"] == "transcript.v1"
    )
    rate, channels = grant["sample_rate_hz"], grant["channels"]
    length = job["end"] - job["start"]
    require(
        grant["encoding"] == "s16le" and 8000 <= rate <= 384000 and 1 <= channels <= 32
    )
    require(0 < length * channels * 2 <= 4194304)
    with args.model.open("rb") as weights:
        require(hashlib.file_digest(weights, "sha256").hexdigest() == pack.sha256)
    context = ssl.create_default_context(cafile=args.ca)
    status, pcm = request(args.host, context, grant, "GET")
    require(status == 200 and len(pcm) == length * channels * 2)

    def decoder(chunks):
        return decode(args.bridge.resolve(), args.model, language, chunks)

    source = dict(library=job["library"], recording=job["recording"])
    for event in transcribe([(job["start"], pcm)], rate, channels, decoder):
        if event["final"]:
            output = dict(
                type="timed",
                text=event["text"],
                words=event["words"],
                revision=event["revision"],
            )
            result = dict(
                **source, start=event["start"], end=event["end"], output=output
            )
            body = json.dumps(
                result, ensure_ascii=False, separators=(",", ":")
            ).encode()
            require(
                len(body) <= 65536
                and request(args.host, context, grant, "POST", body)[0] == 204
            )
        elif selected["mode"] == "backfill":
            continue
        print(
            json.dumps(
                dict(
                    **source,
                    **event,
                    version=1,
                    schema="transcript.v1",
                    job_id=grant["id"],
                    attempt=grant.get("attempt", 1),
                    sample_rate_hz=rate,
                ),
                ensure_ascii=False,
            ),
            flush=True,
        )


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--describe", action="store_true")
    parser.add_argument("--timeline", action="store_true")
    parser.add_argument("--digest", nargs="+")
    weights = parser.add_mutually_exclusive_group()
    weights.add_argument("--model", type=Path)
    weights.add_argument("--packs", type=Path)
    parser.add_argument("--bridge", type=Path)
    parser.add_argument("--ca")
    parser.add_argument("--host", default="127.0.0.1:8787")
    args = parser.parse_args()
    pack = ASR
    if args.packs:
        pack, args.model = active(args.packs, "asr")
    if args.describe:
        print(json.dumps(dict(CAPS, model=pack.model)))
    elif args.timeline:
        print(json.dumps(timeline(map(json.loads, sys.stdin)), ensure_ascii=False))
    elif args.digest:
        print(configuration(args.digest)[1])
    else:
        require(args.ca and args.model and args.bridge)
        run(args, json.load(sys.stdin), pack)


if __name__ == "__main__":
    try:
        main()
    except Exception:
        sys.exit(
            "Transcription failed. Check local model, grant, source format and TLS."
        )
