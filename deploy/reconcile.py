"""Operator-side projection of committed results and replaceable live hypotheses."""

import argparse
from bisect import bisect_left
import json
import subprocess
import sys


def uncovered(intervals, covered):
    """Subtract sorted or overlapping half-open ranges without filling source holes."""
    ordered = sorted(covered)
    for start, end in intervals:
        for a, b in ordered:
            if a >= end:
                break
            if b <= start:
                continue
            if a > start:
                yield start, a
            start = max(start, b)
        if start < end:
            yield start, end


def current(snapshot, events):
    """Invalidate previous attempts on every vault read. Never accept stdin as a final."""
    if not snapshot["audio_available"]:
        return {}
    active = {j["id"]: j for j in snapshot["jobs"] if j["state"] == "leased"}
    return {
        k: e
        for k, e in events.items()
        if all(i in active and active[i]["attempt"] == n for i, n in k)
    }


def ingest(snapshot, events, event):
    if event["version"] != 1 or any(
        event[k] != snapshot[k] for k in ("library", "recording", "sample_rate_hz")
    ):
        raise ValueError("Different recording")
    if event["final"]:
        return
    if event["schema"] == "transcript.v1":
        key = ((event["job_id"], event["attempt"]),)
        op = "transcribe"
    elif event["schema"] == "speaker.v1":
        key = tuple((i, n) for i, n in event["jobs"])
        op = "diarize"
    else:
        raise ValueError("Invalid schema")
    if not key or not current(snapshot, {key: event}):
        return
    jobs = {j["id"]: j for j in snapshot["jobs"]}
    cursor = event["start"]
    for i, _ in key:
        job = jobs[i]
        if job["operation"] != op or job["start"] != cursor:
            raise ValueError("Unexpected job range")
        cursor = job["end"]
    if not event["start"] < event["end"] <= cursor:
        raise ValueError("Out of bounds")
    if op == "diarize" and any(
        not (
            event["start"] <= t["start"] < t["end"] <= event["end"]
            and 1 <= t["speaker"] <= 8
        )
        for t in event["turns"]
    ):
        raise ValueError("Invalid turn")
    if event["revision"] > events.get(key, {}).get("revision", 0):
        events[key] = event


def project(snapshot, events):
    if snapshot["schema"] != "listening.v1":
        raise ValueError("Invalid snapshot")
    events = current(snapshot, events)
    transcripts = {}
    batches = []
    completed = {"transcribe": [], "diarize": []}
    pending = []
    for job in snapshot["jobs"]:
        op = job["operation"]
        result = job["result"]
        if result is None:
            pending.append(
                {
                    k: job[k]
                    for k in (
                        "id",
                        "operation",
                        "start",
                        "end",
                        "state",
                        "attempt",
                        "model",
                        "config_digest",
                    )
                }
            )
            continue
        output = result["output"]
        span = (result["start"], result["end"])
        completed[op].append(span)
        if op == "transcribe":
            transcripts[span] = dict(
                start=span[0],
                end=span[1],
                job_id=job["id"],
                revision=output.get("revision", 1),
                text=output["text"],
                words=output.get("words", []),
                final=True,
            )
        elif output["type"] == "turns":
            batches.append((span, output["turns"], True))
    for event in events.values():
        if event["schema"] == "speaker.v1":
            batches.append(((event["start"], event["end"]), event["turns"], False))
        else:
            job = next(j for j in snapshot["jobs"] if j["id"] == event["job_id"])
            transcripts.setdefault(
                (job["start"], job["end"]),
                dict(
                    start=event["start"],
                    end=event["end"],
                    job_id=job["id"],
                    revision=event["revision"],
                    text=event["text"],
                    words=[],
                    final=False,
                ),
            )

    # A newer speaker pass replaces even explicitly silent spans.
    claimed = []
    turns = []
    for span, items, final in reversed(batches):
        for a, b in uncovered([span], claimed):
            for t in items:
                start, end = max(a, t["start"]), min(b, t["end"])
                if start < end:
                    turns.append(
                        dict(start=start, end=end, speaker=t["speaker"], final=final)
                    )
        claimed.append(span)
    turns.sort(key=lambda t: t["start"])

    # Each track is ordered and non-overlapping, so each word needs at most
    # eight binary searches, even when a recording contains thousands of turns.
    tracks = {}
    for t in turns:
        starts, ends = tracks.setdefault(t["speaker"], ([], []))
        starts.append(t["start"])
        ends.append(max(t["end"], ends[-1] if ends else 0))

    def speakers(a, b):
        labels = []
        for slot, (starts, ends) in tracks.items():
            i = bisect_left(starts, b)
            if i and ends[i - 1] > a:
                labels.append(slot)
        return sorted(labels)

    segments = []
    through = 0
    for (origin, limit), s in sorted(
        transcripts.items(), key=lambda item: (item[0][0], -item[0][1])
    ):
        if s["end"] <= through:
            continue
        segment = dict(s, id=f"{origin}-{limit}")
        words = [
            dict(w, speakers=speakers(w["start"], w["end"]))
            for w in s["words"]
            if w["start"] >= through
        ]
        if origin < through:
            # Untimed text cannot be split safely. Keep the earlier window.
            if not words:
                continue
            segment.update(start=through, text=" ".join(w["text"] for w in words))
        through = s["end"]
        segment.update(words=words, speakers=speakers(segment["start"], through))
        segments.append(segment)
    missing = {
        op: list(uncovered(snapshot["committed"], spans))
        for op, spans in completed.items()
    }
    return dict(
        schema="conversation.v1",
        library=snapshot["library"],
        recording=snapshot["recording"],
        sample_rate_hz=snapshot["sample_rate_hz"],
        committed=snapshot["committed"],
        audio_available=snapshot["audio_available"],
        segments=segments,
        turns=turns,
        missing=missing,
        pending=pending,
    )


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("recording")
    parser.add_argument("--library", required=True)
    parser.add_argument("--omni", default="omni")
    parser.add_argument("--follow", action="store_true")
    args = parser.parse_args()
    events = {}

    def refresh(event=None):
        nonlocal events
        snapshot = json.loads(
            subprocess.check_output(
                [args.omni, "listening", "--library", args.library, args.recording]
            )
        )
        events = current(snapshot, events)
        if event is not None:
            ingest(snapshot, events, event)
        print(json.dumps(project(snapshot, events), ensure_ascii=False), flush=True)

    refresh()
    if args.follow:
        for line in sys.stdin:
            refresh(json.loads(line))


if __name__ == "__main__":
    try:
        main()
    except Exception:
        sys.exit("Cannot reconcile recording. Check access, source and worker events.")
