"""Overlap-aware DER and stable assignment latency on a 10 ms scoring grid."""

from functools import lru_cache
import math


def frames(turns, count):
    grid = [set() for _ in range(count)]
    for a, b, label in turns:
        # Include a frame when its midpoint lies in [a,b).
        for i in range(
            max(0, math.ceil(a * 100 - 0.5)), min(count, math.ceil(b * 100 - 0.5))
        ):
            grid[i].add(label)
    return grid


def mapping(ref, hyp):
    speakers = sorted(set().union(*ref))
    slots = sorted(set().union(*hyp))
    counts = [
        [sum(s in r and h in p for r, p in zip(ref, hyp, strict=True)) for h in slots]
        for s in speakers
    ]

    @lru_cache(None)
    def best(i, mask):
        if i == len(speakers):
            return 0, ()
        options = [best(i + 1, mask)]
        for j, h in enumerate(slots):
            if not mask & (1 << j) and counts[i][j]:
                score, pairs = best(i + 1, mask | (1 << j))
                options.append((score + counts[i][j], pairs + ((speakers[i], h),)))
        return max(options)

    return dict(best(0, 0)[1])


def score(reference, history, seconds):
    count = round(seconds * 100)
    ref = frames(reference, count)
    hyp = frames(history[-1][1], count)
    matched = mapping(ref, hyp)
    clocks = [{} for _ in ref]
    for at, turns in history:
        for i, active in enumerate(frames(turns, count)):
            clocks[i] = {s: clocks[i].get(s, at) for s in active}
    delays = []
    total = miss = false_alarm = confusion = overlap = detected = 0
    for i, (r, h) in enumerate(zip(ref, hyp, strict=True)):
        correct = {matched[s] for s in r if s in matched} & h
        total += len(r)
        miss += max(0, len(r) - len(h))
        false_alarm += max(0, len(h) - len(r))
        confusion += min(len(r), len(h)) - len(correct)
        overlap += len(r) > 1
        detected += len(r) > 1 and len(h) > 1
        delays.extend(max(0, clocks[i][s] - (i + 1) / 100) for s in correct)
    if not total:
        raise ValueError("Missing reference speech")
    report = dict(
        reference_frames=total,
        miss=miss,
        false_alarm=false_alarm,
        confusion=confusion,
        overlap_frames=overlap,
        overlap_detected=detected,
        correct=len(delays),
        der_pct=round(100 * (miss + false_alarm + confusion) / total, 2),
        p95_ms=p95(delays),
    )
    return report, delays


def p95(delays):
    return (
        round(sorted(delays)[math.ceil(0.95 * len(delays)) - 1] * 1000)
        if delays
        else None
    )


def summarize(records):
    reports = {}
    delays = []
    for name, ref, history in records:
        report, times = score(ref, history, 60)
        reports[name] = report
        delays.extend(times)
    pooled = {
        k: sum(r[k] for r in reports.values())
        for k in (
            "reference_frames",
            "miss",
            "false_alarm",
            "confusion",
            "overlap_frames",
            "overlap_detected",
            "correct",
        )
    }
    pooled["der_pct"] = round(
        100
        * sum(pooled[k] for k in ("miss", "false_alarm", "confusion"))
        / pooled["reference_frames"],
        2,
    )
    pooled["p95_ms"] = p95(delays)
    return dict(meetings=reports, pooled=pooled)
