"""Original sample frames are the only clock. Each run owns its resampler and decoder."""


def runs(windows, stride):
    """Coalesce ordered, possibly nested retries before feeding stateful filters."""
    origin = None
    data = bytearray()
    previous = -1
    for start, pcm in windows:
        if start < previous or not pcm or len(pcm) % stride:
            raise ValueError("Unordered or incomplete PCM")
        previous = start
        if origin is None:
            origin = start
        offset = (start - origin) * stride
        if offset > len(data):
            yield origin, bytes(data)
            origin, data, offset = start, bytearray(), 0
        overlap = min(len(data) - offset, len(pcm))
        if data[offset : offset + overlap] != pcm[:overlap]:
            raise ValueError("Conflicting source samples")
        data.extend(pcm[overlap:])
    if data:
        yield origin, bytes(data)


def blocks(pcm, rate, channels):
    import numpy as np
    import soxr

    audio = np.frombuffer(pcm, "<i2").reshape(-1, channels)
    mono = audio.mean(axis=1, dtype=np.float32) / np.float32(32768)
    if rate != 16000:
        mono = soxr.resample(mono, rate, 16000, quality="HQ")
    for i in range(0, len(mono), 1600):
        yield mono[i : i + 1600]


def revisions(start, end, rate, results):
    """Interims replace the current hypothesis. Endpoint finals seal only a prefix."""
    segments, words = [], []
    previous = ""
    revision = 0
    through = start
    sealed = False

    def position(frame):
        return min(end, start + (frame * rate + 8000) // 16000)

    for sealed, frames, text, offsets in results:
        through = max(through, position(frames))
        text = text.strip()
        if sealed:
            for begin, stop, token in offsets:
                left, right = position(begin * 16), position(stop * 16)
                if (
                    left < start
                    or left >= right
                    or (words and left < words[-1]["start"])
                ):
                    raise ValueError("Invalid word offsets")
                words.append(dict(start=left, end=right, text=token))
            if text:
                segments.append(text)
            continue
        current = " ".join(segments + [text]).strip()
        if current and current != previous and through > start:
            revision += 1
            previous = current
            yield dict(
                start=start, end=through, revision=revision, text=current, final=False
            )
    if not sealed:
        raise ValueError("Missing ASR final")
    yield dict(
        start=start,
        end=end,
        revision=revision + 1,
        text=" ".join(segments),
        words=words,
        final=True,
    )


def transcribe(windows, rate, channels, decoder):
    for start, pcm in runs(windows, 2 * channels):
        end = start + len(pcm) // (2 * channels)
        yield from revisions(start, end, rate, decoder(blocks(pcm, rate, channels)))


def timeline(events):
    """Project finalized jobs from one recording onto a single source timeline."""
    identity = None
    seen = {}
    for event in events:
        key = (event["library"], event["recording"], event["sample_rate_hz"])
        if identity is None:
            identity = key
        if (
            key != identity
            or event["schema"] != "transcript.v1"
            or event["version"] != 1
        ):
            raise ValueError("Different source or schema")
        if not event["final"]:
            continue
        start, end = event["start"], event["end"]
        if (
            start < 0
            or end <= start
            or any(not start <= w["start"] < w["end"] <= end for w in event["words"])
        ):
            raise ValueError("Invalid source timing")
        if seen.setdefault(event["job_id"], event) != event:
            raise ValueError("Conflicting final")
    words = []
    gaps = []
    covered = None
    for event in sorted(
        seen.values(), key=lambda e: (e["start"], -e["end"], e["job_id"])
    ):
        start, end = event["start"], event["end"]
        if covered is not None:
            if end <= covered:
                continue
            if start > covered:
                gaps.append(dict(start=covered, end=start))
        for word in event["words"]:
            # Earlier windows own the overlap. Keep repeated words at distinct times.
            if covered is not None and word["start"] < covered:
                if word["end"] <= covered or (
                    words and words[-1]["end"] > word["start"]
                ):
                    continue
            words.append(word)
        covered = end
    if not seen:
        raise ValueError("No final results")
    return dict(
        library=identity[0],
        recording=identity[1],
        sample_rate_hz=identity[2],
        words=words,
        gaps=gaps,
    )
