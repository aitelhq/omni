import unittest
from unittest.mock import patch
from .__main__ import CAPS, DIGEST, crop, validate, run
from .metrics import score
from deploy.packs import CATALOG


class Diarization(unittest.TestCase):
    def test_slots_survive_split(self):
        turns = [(0.0, 0.7, 4), (0.2, 1.0, 2)]
        a = crop(turns, 44100, 0, 17281)
        b = crop(turns, 44100, 17281, 44100)
        self.assertEqual([t["speaker"] for t in a], [4, 2])
        self.assertEqual([t["speaker"] for t in b], [4, 2])
        self.assertEqual(a[1]["start"], 8820)
        self.assertEqual(a[0]["end"], b[0]["start"])
        self.assertEqual(b[0]["end"], 30870)
        self.assertEqual(crop([], 44100, 0, 17281), [])

    def test_recording_identity_before_network(self):
        def grant(recording, start, end):
            return dict(
                job=dict(
                    start=start,
                    end=end,
                    library="demo",
                    recording=recording,
                    operation="diarize",
                    model=CAPS["model"],
                    config_digest=DIGEST,
                ),
                sample_rate_hz=16000,
                channels=1,
                encoding="s16le",
                dispatch=dict(
                    version=1,
                    mode="live",
                    adapter=CAPS["id"],
                    hardware="metal",
                    output="speaker.v1",
                    languages=[],
                ),
            )

        a = grant("a", 0, 4)
        b = grant("a", 4, 6)
        self.assertEqual(validate([a, b]), ("demo", "a", 16000, 1, "live"))
        earlier = CATALOG["diarization-initial"]
        with self.assertRaises(RuntimeError):
            validate([a, b], pack=earlier)
        with patch("deploy.diarization.__main__.request") as network:
            for bad in (
                [],
                [b],
                [a, a],
                [a, grant("b", 4, 6)],
                [a, grant("a", 5, 7)],
                [a, dict(b, channels=2)],
            ):
                with self.assertRaises(RuntimeError):
                    run(None, bad)
            network.assert_not_called()

    def test_overlap_permutation_and_revisions(self):
        ref = [(0, 0.5, 1), (0.25, 0.75, 2)]
        pred = [(0, 0.5, 7), (0.25, 0.75, 4)]
        result, latencies = score(ref, [(0.75, pred), (0.8, pred[:1]), (1, pred)], 1)
        self.assertEqual(result["der_pct"], 0)
        self.assertEqual(result["overlap_detected"], 25)
        self.assertEqual(len(latencies), 100)
        self.assertAlmostEqual(max(latencies), 0.74)
        self.assertEqual(result["p95_ms"], 720)

    def test_error_components_and_no_correct_latency(self):
        ref = [(0, 0.5, 1), (0.5, 1, 2), (0.1, 0.2, 2)]
        report, _ = score(ref, [(2, [(0, 1.25, 3)])], 2)
        self.assertEqual(
            (report["miss"], report["false_alarm"], report["confusion"]), (10, 25, 40)
        )
        silent, _ = score(ref, [(2, [])], 2)
        self.assertEqual(silent["der_pct"], 100)
        self.assertIsNone(silent["p95_ms"])

    def test_resampling_is_continuous_across_grants(self):
        try:
            import numpy as np
            import soxr
        except ImportError:
            self.skipTest("Optional audio dependencies missing")
        from .__main__ import blocks

        audio = np.arange(44100, dtype="<i2")
        expected = soxr.resample(audio.astype(np.float32) / 32768, 44100, 16000)
        grants = [
            {"job": {"start": a, "end": b}} for a, b in [(0, 17003), (17003, 44100)]
        ]

        def fetch(g):
            j = g["job"]
            return 200, audio[j["start"] : j["end"]].tobytes()

        actual = np.concatenate(list(blocks(grants, fetch, 44100, 1)))
        np.testing.assert_allclose(actual, expected, atol=1e-5)

    def test_rejected_commit_suppresses_final_and_releases_stream(self):
        from unittest.mock import MagicMock
        import io
        import json
        from .__main__ import SHA

        grant = dict(
            id="a" * 64,
            job=dict(
                start=0,
                end=2560,
                library="demo",
                recording="rec",
                operation="diarize",
                model=CAPS["model"],
                config_digest=DIGEST,
            ),
            sample_rate_hz=16000,
            channels=1,
            encoding="s16le",
            dispatch=dict(
                version=1,
                mode="live",
                adapter=CAPS["id"],
                hardware="metal",
                output="speaker.v1",
                languages=[],
            ),
        )
        with (
            patch(
                "deploy.diarization.__main__.hashlib.file_digest", create=True
            ) as digest,
            patch("deploy.diarization.__main__.ssl.create_default_context"),
            patch("deploy.diarization.__main__.request", return_value=(403, b"")),
            patch("deploy.diarization.__main__.blocks", return_value=[range(2560)]),
            patch("deploy.diarization.__main__.stream") as session,
            patch("sys.stdout", new_callable=io.StringIO) as output,
        ):
            digest.return_value.hexdigest.return_value = SHA
            session.return_value.__enter__.return_value.return_value = [(0, 0.16, 1)]
            with self.assertRaises(RuntimeError):
                run(MagicMock(generation=None), [grant])
            session.return_value.__exit__.assert_called_once()
            self.assertFalse(json.loads(output.getvalue())["final"])
