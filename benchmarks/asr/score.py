"""Score matched replays without a model, accelerator or network."""

import json
import math
import re
import sys
import unicodedata
from pathlib import Path


def units(group, text):
    normalized = unicodedata.normalize("NFKC", text).casefold()
    cleaned = "".join(c if c.isalnum() else " " for c in normalized if c not in "'’")
    if group == "ko":
        return list("".join(cleaned.split()))
    if group == "en":
        return cleaned.split()
    if group == "mixed":
        return re.findall(r"[가-힣]|[^가-힣 ]+", cleaned)
    raise ValueError(group)


def distance(ref, hyp):
    row = list(range(len(hyp) + 1))
    for i, expected in enumerate(ref, 1):
        nxt = [i]
        for j, actual in enumerate(hyp, 1):
            nxt.append(min(nxt[-1] + 1, row[j] + 1, row[j - 1] + (expected != actual)))
        row = nxt
    return row[-1]


def p95(values):
    return sorted(values)[math.ceil(0.95 * len(values)) - 1]


def summarize(rows):
    latencies = [r["first_ms"] for r in rows if r["first_ms"] is not None]
    edits = sum(r["edits"] for r in rows)
    count = sum(r["units"] for r in rows)
    return dict(
        samples=len(rows),
        edits=edits,
        units=count,
        error_pct=round(100 * edits / count, 2),
        p95_first_ms=p95(latencies) if latencies else None,
        no_first_text=len(rows) - len(latencies),
        p95_tail_ms=p95([r["total_ms"] - round(r["frames"] / 16) for r in rows]),
        missing_script=sum(r.get("missing_script", False) for r in rows),
    )


def score(manifest, outputs, groups=("ko", "en", "mixed")):
    if not manifest or manifest[0]["group"] != "warmup":
        raise ValueError("Missing warmup")
    seen = set()
    rows = []
    for sample, result in zip(manifest, outputs, strict=True):
        key = sample["sha256"]
        if key != result["sha256"] or key in seen:
            raise ValueError("Missing, reordered or duplicate audio")
        seen.add(key)
        group = sample["group"]
        if group == "warmup":
            continue
        ref = units(group, sample["reference"])
        hyp = units(group, result["text"])
        if not ref:
            raise ValueError("Empty reference")
        row = {k: result[k] for k in ("sha256", "frames", "first_ms", "total_ms")}
        row.update(
            group=group, files=sample["files"], units=len(ref), edits=distance(ref, hyp)
        )
        if group == "mixed":
            row["missing_script"] = not all(
                re.search(pattern, result["text"])
                for pattern in ("[가-힣]", "[a-zA-Z]")
            )
        rows.append(row)
    summary = {
        group: summarize([r for r in rows if r["group"] == group]) for group in groups
    }
    return dict(
        peak_rss_bytes=max(r["rss"] for r in outputs), summary=summary, clips=rows
    )


def compare(manifest, candidates, controls=None):
    reports = {name: score(manifest, outputs) for name, outputs in candidates.items()}
    if (
        len(
            {tuple(r["frames"] for r in report["clips"]) for report in reports.values()}
        )
        != 1
    ):
        raise ValueError("Frame count mismatch")
    if controls is not None:
        subset = [r for r in manifest if r["group"] in ("warmup", "mixed")]
        for name, outputs in controls.items():
            control = score(subset, outputs, ("mixed",))
            expected = [
                r["frames"] for r in reports[name]["clips"] if r["group"] == "mixed"
            ]
            if expected != [r["frames"] for r in control["clips"]]:
                raise ValueError("Mixed control frame count mismatch")
            reports[name]["switch"] = control
    return reports


if __name__ == "__main__":
    manifest = json.loads(Path(sys.argv[1]).read_text())

    def read(paths):
        return {
            name: [json.loads(line) for line in Path(path).read_text().splitlines()]
            for name, path in zip(("kanana", "nemotron"), paths, strict=True)
        }

    print(
        json.dumps(compare(manifest, read(sys.argv[2:4]), read(sys.argv[4:])), indent=2)
    )
