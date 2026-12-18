"""Exercise the CLI with synthetic speech and known turn boundaries."""

import json
from pathlib import Path
import sys
import tempfile
import wave

from deploy.test_server import recording
from deploy.worker import request


def exercise(root, model, wav):
    with wave.open(str(wav)) as file:
        assert (file.getnchannels(), file.getframerate(), file.getsampwidth()) == (
            1,
            16000,
            2,
        )
        pcm = file.readframes(12 * 16000)
    assert len(pcm) >= 96000
    with recording(root, [pcm], 16000, 1) as (cli, host, _, context, rec, ranges):
        spec = root / "input.json"

        def write(**fields):
            spec.write_text(json.dumps(dict(library="demo", **fields)))
            return spec

        start, end = ranges[0]
        job = cli(
            "enqueue",
            write(
                recording=rec,
                start=start,
                end=end,
                operation="diarize",
                model="synthetic@1",
                config_digest="a" * 64,
            ),
        )
        token = root / "lease"
        cli("lease", "--library", "demo", "--operation", "diarize", "--out", token)
        turn = dict(speaker=1, start=start, end=end)
        body = dict(
            library="demo",
            recording=rec,
            start=start,
            end=end,
            output=dict(type="turns", turns=[turn]),
        )
        assert (
            request(
                host, context, json.loads(token.read_bytes()), "POST", json.dumps(body)
            )[0]
            == 204
        )

        def decide(value):
            return cli(
                "consent",
                write(
                    participant="fixture",
                    decision=value,
                    scope="voice_profile_and_matching",
                    evidence="synthetic-" + value,
                ),
            )

        grant = decide("allow")
        write(participant="fixture", grant=grant, job=job, turn=turn)

        def run():
            return json.loads(
                cli("embed", spec, "--python", sys.executable, "--model", model)
            )

        first, second = run(), run()
        assert set(first) == {"id", "model", "reused"} and not first["reused"]
        assert second == dict(first, reused=True)

        def count():
            return json.loads(cli("preview", "--library", "demo", rec))[
                "voice_profiles"
            ]

        assert count() == 1
        decide("withdraw")
        assert count() == 0
        print("Extracted, reused and revoked one synthetic profile", end, "frames")


if __name__ == "__main__":
    for path in sys.argv[2:]:
        with tempfile.TemporaryDirectory() as tmp:
            exercise(Path(tmp), Path(sys.argv[1]), Path(path))
