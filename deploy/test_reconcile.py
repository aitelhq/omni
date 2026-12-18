import unittest

from .asr.__main__ import CAPS, configuration
from .diarization.__main__ import DIGEST, pass_digest
from .reconcile import ingest, project, uncovered
from .recover import plan

SOURCE = dict(library="demo", recording="r", sample_rate_hz=16000)


def snapshot(*jobs):
    return dict(
        **SOURCE,
        schema="listening.v1",
        channels=1,
        audio_available=True,
        committed=[[0, 100]],
        jobs=list(jobs),
    )


def job(key, op="transcribe", start=0, end=100, output=None):
    result = dict(start=start, end=end, output=output) if output else None
    return dict(
        id=key,
        start=start,
        end=end,
        operation=op,
        state="done" if output else "leased",
        result=result,
        attempt=1,
        model=CAPS["model"],
        config_digest=configuration(["ko"])[1],
    )


class Reconcile(unittest.TestCase):
    def test_late_overlap_replaces_without_repeating_text(self):
        speech = job(
            "t",
            output=dict(
                type="timed",
                text="네 yes",
                revision=5,
                words=[
                    dict(start=0, end=50, text="네"),
                    dict(start=50, end=100, text="yes"),
                ],
            ),
        )
        speakers = job("s", "diarize")
        state = snapshot(speech, speakers)
        events = {}
        original = project(state, events)["segments"][0]
        event = dict(
            **SOURCE,
            schema="speaker.v1",
            version=1,
            jobs=[["s", 1]],
            start=0,
            end=100,
            turns=[
                dict(start=0, end=60, speaker=1),
                dict(start=50, end=100, speaker=2),
            ],
            revision=3,
            final=False,
        )
        for e in [event, event, dict(event, revision=2, turns=[])]:
            ingest(state, events, e)
        live = project(state, events)
        self.assertEqual(
            [w["speakers"] for w in live["segments"][0]["words"]], [[1], [1, 2]]
        )
        final = job(
            "s",
            "diarize",
            output=dict(type="turns", turns=[dict(start=50, end=90, speaker=3)]),
        )
        corrected = project(snapshot(speech, final), events)
        for view in [live, corrected]:
            self.assertEqual(
                [(s["id"], s["text"]) for s in view["segments"]],
                [(original["id"], "네 yes")],
            )
        self.assertEqual(corrected["segments"][0]["speakers"], [3])
        silence = job("later", "diarize", output=dict(type="turns", turns=[]))
        self.assertEqual(project(snapshot(speech, final, silence), events)["turns"], [])

    def test_previous_lease_cannot_override_new_or_final(self):
        task = job("t")
        state = snapshot(task)
        event = dict(
            **SOURCE,
            schema="transcript.v1",
            version=1,
            job_id="t",
            attempt=1,
            revision=99,
            text="old",
            start=0,
            end=55,
            final=False,
        )
        events = {}
        ingest(state, events, event)
        with self.assertRaises(ValueError):
            ingest(state, events, dict(event, recording="other"))
        task["attempt"] = 2
        self.assertFalse(project(state, events)["segments"])
        ingest(state, events, dict(event, attempt=2, revision=1, text="new"))
        ingest(state, events, event)
        self.assertEqual(project(state, events)["segments"][0]["text"], "new")
        a = job("t", output=dict(type="timed", text="first"))
        b = job("u", output=dict(type="timed", text="corrected"))
        view = project(snapshot(a, b), events)
        self.assertEqual([s["text"] for s in view["segments"]], ["corrected"])

    def test_recovery_holes_and_expired_jobs(self):
        self.assertEqual(
            list(uncovered([[0, 100], [110, 175]], [(5, 30), (10, 45), (80, 115)])),
            [(0, 5), (45, 80), (115, 175)],
        )
        active = job("x", start=5, end=20)
        state = snapshot(active)
        state["committed"] = [[0, 30], [50, 100]]
        with self.assertRaises(ValueError):
            plan(state, ["ko"])
        active["state"] = "expired"
        batch = plan(state, ["ko"])
        self.assertEqual(
            [(x["job"]["start"], x["job"]["end"], x["id"]) for x in batch],
            [(0, 5, None), (5, 20, "x"), (20, 30, None), (50, 100, None)],
        )
        with self.assertRaises(ValueError):
            plan(state)
        state["audio_available"] = False
        self.assertEqual(plan(state, ["ko"]), [])

    def test_speaker_recovery_after_partial_commit(self):
        first = job("a" * 64, "diarize", end=40, output=dict(type="turns", turns=[]))
        batch = plan(snapshot(first))
        self.assertEqual(batch[0]["job"]["start"], 0)
        self.assertEqual(batch[0]["generation"], first["id"])
        self.assertEqual(
            batch[0]["job"]["config_digest"], pass_digest(DIGEST, first["id"])
        )
