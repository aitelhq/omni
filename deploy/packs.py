"""Offline model catalog and atomic selection for the local Metal workers."""

import argparse
from dataclasses import asdict, dataclass, replace
import hashlib
import json
import os
from pathlib import Path
import platform
import shutil
import subprocess
import sys
import tempfile


@dataclass(frozen=True)
class Pack:
    worker: str
    origin: str
    artifact: str
    revision: str
    sha256: str
    size: int
    languages: tuple[str, ...]
    min_memory_mib: int
    license: str = "OpenMDW 1.1"
    hardware: str = "macOS arm64 Metal"
    runtime: str = "NeMo-Speech.cpp@745f1fc2bcee76df5a1640a3a924280d5cb461d6"

    @property
    def model(self):
        return f"{self.artifact.removesuffix('.gguf')}@{self.revision}"


# Trust comes from the reviewed checkout. Media supplies bytes only.
ASR = Pack(
    "asr",
    "https://huggingface.co/nvidia/nemotron-3.5-asr-streaming-0.6b",
    "nemotron-3.5-asr-streaming-0.6b.q8_0.gguf",
    "ea30d66debe3740a08b573244286791d423d6b3e",
    "3fc991d3badad7277c11030a7519832cddaf2057aafed6d4b25147e953a070b1",
    742090464,
    ("ko", "en"),
    8192,
)
DIAR = Pack(
    "diarization",
    "https://huggingface.co/nvidia/Nemotron-3-Diarization",
    "Nemotron-3-Diarization.q8_0.gguf",
    "52a432672732425e4c19765b9fec9b5810e6f4ba",
    "08456d9e22cd9a323c0364d98375f3746d6e68507ebb705cd46438c534c7a3a1",
    107012128,
    (),
    4096,
)
CATALOG = {
    "asr": ASR,
    "diarization": DIAR,
    "diarization-initial": replace(
        DIAR, revision="f667ed73aee57d40cc39428eb768b4fd87a0a29e"
    ),
}


def compatible(worker, key):
    pack = CATALOG.get(key)
    if pack is None or pack.worker != worker:
        raise ValueError("Unknown or incompatible model pack")
    return pack


def check_host(pack):
    if sys.platform != "darwin" or platform.machine() != "arm64":
        raise ValueError(f"Requires {pack.hardware}")
    if (
        os.sysconf("SC_PHYS_PAGES") * os.sysconf("SC_PAGE_SIZE")
        < pack.min_memory_mib << 20
    ):
        raise ValueError("Insufficient physical memory")


def selection(root, worker):
    path = root / f"{worker}.json"
    state = json.loads(path.read_bytes())
    compatible(worker, state["active"])
    if state["previous"] is not None:
        compatible(worker, state["previous"])
    return state


def active(root, worker):
    pack = compatible(worker, selection(root, worker)["active"])
    check_host(pack)
    return pack, root / pack.sha256


def verify(path, pack):
    if path.is_symlink() or not path.is_file() or path.stat().st_size != pack.size:
        raise ValueError("Invalid weights file or size")
    with path.open("rb") as data:
        if hashlib.file_digest(data, "sha256").hexdigest() != pack.sha256:
            raise ValueError("Weights checksum mismatch")


def probe(worker, runtime, weights):
    # Native initialization may abort or hang. Keep it outside the installer.
    subprocess.run(
        [
            sys.executable,
            "-m",
            "deploy.pack_probe",
            worker,
            runtime.resolve(strict=True),
            weights,
        ],
        stdin=subprocess.DEVNULL,
        check=True,
        timeout=120,
    )


def switch(root, worker, runtime, *, key=None, source=None):
    """With no key, restore the previous verified revision."""
    if sys.platform == "win32":
        raise ValueError("Model installation requires Apple Silicon")
    import fcntl

    root.mkdir(mode=0o700, parents=True, exist_ok=True)
    if (
        root.is_symlink()
        or root.stat().st_uid != os.getuid()
        or root.stat().st_mode & 0o022
    ):
        raise ValueError("Use a private, operator-owned model directory")
    pointer = root / f"{worker}.json"
    with (root / ".lock").open("a") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX)
        state = selection(root, worker) if pointer.exists() else {}
        if key is None:
            key = state.get("previous")
            if not key:
                raise ValueError("No previous revision")
        pack = compatible(worker, key)
        check_host(pack)
        target = root / pack.sha256
        needed = pack.size if source else 0
        if shutil.disk_usage(root).free < needed + (1 << 20):
            raise ValueError("Insufficient free disk space")
        with tempfile.TemporaryDirectory(dir=root) as tmp:
            candidate = target
            if source:
                if not source.is_file() or source.stat().st_size != pack.size:
                    raise ValueError("Invalid source file or size")
                candidate = Path(tmp) / "weights"
                with source.open("rb") as data, candidate.open("xb") as out:
                    remaining = pack.size
                    while remaining:
                        block = data.read(min(remaining, 1024 * 1024))
                        if not block:
                            raise ValueError("Truncated weights")
                        out.write(block)
                        remaining -= len(block)
                    if data.read(1):
                        raise ValueError("Oversized weights")
                    out.flush()
                    os.fsync(out.fileno())
            verify(candidate, pack)
            probe(worker, runtime, candidate)
            if source:
                candidate.replace(target)
            if state.get("active") != key:
                new = Path(tmp) / "selection"
                with new.open("x") as out:
                    json.dump(dict(active=key, previous=state.get("active")), out)
                    out.flush()
                    os.fsync(out.fileno())
                new.replace(pointer)
        return pack


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--root", type=Path)
    commands = parser.add_subparsers(dest="action", required=True)
    commands.add_parser("manifest")
    for action in ("install", "rollback", "status"):
        cmd = commands.add_parser(action)
        cmd.add_argument("worker", choices=["asr", "diarization"])
        if action != "status":
            cmd.add_argument("--runtime", type=Path, required=True)
        if action == "install":
            cmd.add_argument("key", choices=CATALOG)
            cmd.add_argument("source", type=Path)
    args = parser.parse_args()
    if args.action == "manifest":
        print(json.dumps({k: asdict(p) for k, p in CATALOG.items()}, indent=2))
        return
    if not args.root:
        parser.error("--root required")
    if args.action == "status":
        print(json.dumps(selection(args.root, args.worker)))
        return
    pack = switch(
        args.root,
        args.worker,
        args.runtime,
        key=getattr(args, "key", None),
        source=getattr(args, "source", None),
    )
    print(pack.model)


if __name__ == "__main__":
    try:
        main()
    except (
        ValueError,
        KeyError,
        TypeError,
        OSError,
        subprocess.SubprocessError,
    ) as error:
        sys.exit(f"Model pack operation failed: {error}")
