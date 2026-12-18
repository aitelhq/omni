"""Download pinned FLEURS dev data outside the repository and prepare paired PCM."""

from hashlib import sha256
from pathlib import Path
import json
import subprocess
import sys
import tarfile

REV = "70bb2e84b976b7e960aa89f1c648e09c59f894dd"
HASHES = {
    "ko_kr": (
        "6b236de107c6a1672233f6d710d26adfdb55570a3e6e35aca9dc4ff2be01cea4",
        "496edcb5323e75b4a2830f5b5623684a0baf86d3728101853fd4fe503372157c",
    ),
    "en_us": (
        "9d57ee7e91e9d4c92edb39f6bbea668ef8dc2a3ff96eb510d5580b2ad05d17ec",
        "2658fda72f199e12676ecac9415094667a4e14e149b146e568ea00b2a2f0954c",
    ),
}


def prepare(root, locale):
    for suffix, remote, digest in zip(
        (".tsv", ".tar.gz"), ("dev.tsv", "audio/dev.tar.gz"), HASHES[locale]
    ):
        path = root / (locale + suffix)
        if not path.exists():
            url = f"https://huggingface.co/datasets/google/fleurs/resolve/{REV}/data/{locale}/{remote}"
            subprocess.run(
                ["curl", "-fsSL", "--retry", "3", url, "-o", path], check=True
            )
        if sha256(path.read_bytes()).hexdigest() != digest:
            raise ValueError(f"Checksum mismatch for {path}")
    rows = {}
    for line in (root / (locale + ".tsv")).read_text().splitlines():
        uid, name, _, ref, _, samples, _ = line.split("\t")
        if 48000 <= int(samples) <= 144000:
            rows.setdefault(uid, (name, ref))
        if len(rows) == 21:
            break
    if len(rows) != 21:
        raise ValueError("Insufficient unique prompts")
    selected = dict(rows.values())
    audio = {}
    with tarfile.open(path, "r|gz") as archive:
        for item in archive:
            name = Path(item.name).name
            if name in selected and item.isfile():
                audio[name] = subprocess.check_output(
                    [
                        "ffmpeg",
                        "-loglevel",
                        "error",
                        "-i",
                        "-",
                        "-ac",
                        "1",
                        "-ar",
                        "16000",
                        "-f",
                        "f32le",
                        "-",
                    ],
                    input=archive.extractfile(item).read(),
                )
    return [(name, ref, audio[name]) for name, ref in rows.values()]


def generate(root):
    root.mkdir(parents=True, exist_ok=True)
    ko, en = (prepare(root, locale) for locale in HASHES)
    manifest = []

    def emit(group, parts):
        pcm = bytes(4000 * 4).join(p[2] for p in parts)
        key = sha256(pcm).hexdigest()
        (root / (key + ".pcm")).write_bytes(pcm)
        manifest.append(
            dict(
                group=group,
                files=[p[0] for p in parts],
                reference=" ".join(p[1] for p in parts),
                sha256=key,
            )
        )

    emit("warmup", [ko[0], en[0]])
    for i in range(1, 11):
        emit("ko", [ko[i]])
        emit("en", [en[i]])
        pair = [ko[i + 10], en[i + 10]]
        emit("mixed", pair if i % 2 else pair[::-1])
    (root / "manifest.json").write_text(
        json.dumps(manifest, ensure_ascii=False, indent=2)
    )


if __name__ == "__main__":
    generate(Path(sys.argv[1]))
