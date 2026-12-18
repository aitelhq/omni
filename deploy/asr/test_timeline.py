import unittest
from unittest.mock import patch

from .__main__ import configuration, run
from .timeline import runs, revisions, timeline, transcribe


class Timeline(unittest.TestCase):
    def test_retry_nested_and_gap(self):
        windows = [
            (1, b"aabbcc"),
            (1, b"aabbcc"),
            (2, b"bb"),
            (3, b"ccdd"),
            (100, b"ee"),
        ]
        self.assertEqual(list(runs(windows, 2)), [(1, b"aabbccdd"), (100, b"ee")])
        for bad in [[(1, b"a")], [(2, b"aa"), (1, b"bb")], [(3, b"xx"), (3, b"yy")]]:
            with self.assertRaises(ValueError):
                list(runs(bad, 2))

    def test_original_clock_and_endpoint_replacement(self):
        origin = 2**53 + 1
        steps = [
            (False, 1600, "안", []),
            (False, 1600, "안", []),
            (True, 3200, "안녕", [(11, 110, "안녕")]),
            (False, 4800, "he", []),
            (True, 6400, "hello", [(201, 400, "hello")]),
        ]
        out = list(revisions(origin, origin + 17639, 44100, steps))
        self.assertEqual([r["revision"] for r in out], [1, 2, 3])
        self.assertEqual(out[0]["end"], origin + 4410)
        self.assertEqual(out[1]["text"], "안녕 he")
        self.assertEqual(out[-1]["text"], "안녕 hello")
        self.assertEqual(out[-1]["words"][0]["start"], origin + 485)
        self.assertEqual(out[-1]["words"][-1]["end"], origin + 17639)
        with self.assertRaises(ValueError):
            list(revisions(origin, origin + 17639, 44100, steps[:-1]))

    def test_gap_resets_decoder(self):
        with patch("deploy.asr.timeline.blocks", side_effect=lambda pcm, *args: pcm):
            events = list(
                transcribe(
                    [(0, b"aabb"), (1, b"bbcc"), (100, b"ddee")],
                    16000,
                    1,
                    lambda pcm: [(True, len(pcm) // 2, pcm.decode(), [])],
                )
            )
        self.assertEqual(
            [(r["start"], r["end"], r["text"]) for r in events],
            [(0, 3, "aabbcc"), (100, 102, "ddee")],
        )

    def test_per_recording_timeline(self):
        def event(start, end, spans):
            return dict(
                library="demo",
                recording="rec",
                sample_rate_hz=44100,
                schema="transcript.v1",
                version=1,
                final=True,
                job_id=str(start),
                start=start,
                end=end,
                words=[dict(start=a, end=b, text="yes") for a, b in spans],
            )

        first = event(0, 10, [(1, 3), (7, 10)])
        second = event(6, 20, [(7, 11), (12, 15)])
        last = event(57, 60, [(58, 60)])
        view = timeline([second, last, first, first, dict(last, final=False)])
        self.assertEqual([w["start"] for w in view["words"]], [1, 7, 12, 58])
        self.assertEqual(view["gaps"], [dict(start=20, end=57)])
        for invalid in (
            dict(first, recording="other"),
            dict(first, end=20),
            dict(first, end=1),
        ):
            with self.assertRaises(ValueError):
                timeline([first, invalid])

    def test_language_scope(self):
        self.assertEqual(configuration(["en", "ko"]), configuration(["ko", "en"]))
        self.assertNotEqual(configuration(["ko"]), configuration(["en"]))
        for invalid in ([], ["fr"], ["en", "en"]):
            with self.assertRaises(RuntimeError):
                configuration(invalid)
        with patch("deploy.asr.__main__.request") as network:
            with self.assertRaises(RuntimeError):
                run(
                    None,
                    dict(job=dict(model="unknown"), dispatch=dict(languages=["ko"])),
                )
            network.assert_not_called()

    def test_denied_submission_never_emits_a_final(self):
        import io
        import json
        from types import SimpleNamespace
        from unittest.mock import MagicMock
        from .__main__ import CAPS, SHA

        args = MagicMock()
        grant = dict(
            id="a" * 64,
            encoding="s16le",
            sample_rate_hz=16000,
            channels=1,
            job=dict(
                library="demo",
                recording="r",
                start=1,
                end=2,
                model=CAPS["model"],
                config_digest=configuration(["ko"])[1],
                operation="transcribe",
            ),
            dispatch=dict(
                version=1,
                adapter=CAPS["id"],
                hardware="metal",
                mode="live",
                output="transcript.v1",
                languages=["ko"],
            ),
        )
        steps = [
            dict(start=1, end=2, text="안녕", revision=1, final=False),
            dict(start=1, end=2, text="안녕", revision=2, final=True, words=[]),
        ]
        with (
            patch(
                "deploy.asr.__main__.hashlib.file_digest",
                create=True,
                return_value=SimpleNamespace(hexdigest=lambda: SHA),
            ),
            patch("deploy.asr.__main__.ssl.create_default_context"),
            patch(
                "deploy.asr.__main__.request", side_effect=[(200, b"xx"), (403, b"")]
            ),
            patch("deploy.asr.__main__.transcribe", return_value=steps),
            patch("sys.stdout", new_callable=io.StringIO) as output,
        ):
            with self.assertRaises(RuntimeError):
                run(args, grant)
            self.assertFalse(json.loads(output.getvalue())["final"])
