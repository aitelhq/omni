"""Build a native candidate and verify its signed manifest before installation."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import platform
import subprocess
import tempfile
from zipfile import ZipFile, ZIP_DEFLATED


def target():
    arch = platform.machine().lower()
    if arch in ("amd64", "x86_64"):
        arch = "x86_64"
    elif arch in ("arm64", "aarch64"):
        arch = "arm64"
    else:
        raise ValueError("unsupported architecture")
    system = {"Darwin": "macos", "Linux": "linux", "Windows": "windows"}[platform.system()]
    return system + "-" + arch


def verify(folder, public):
    manifest = folder / "manifest.json"
    subprocess.run(["openssl", "pkeyutl", "-verify", "-rawin", "-pubin",
                    "-inkey", public, "-in", manifest, "-sigfile", folder / "manifest.sig"], check=True)
    data = json.loads(manifest.read_bytes())
    archive = folder / ("omni-" + target() + ".zip")
    if data["target"] != target() or data["archive"] != archive.name:
        raise ValueError("wrong target")
    if hashlib.sha256(archive.read_bytes()).hexdigest() != data["sha256"]:
        raise ValueError("bundle digest mismatch")
    expected = f"{data['sha256']}  {archive.name}\n"
    if (folder / "SHA256SUMS").read_text(encoding="ascii") != expected:
        raise ValueError("checksum list differs from signed manifest")
    return archive


def build(folder, private, public):
    folder.mkdir(mode=0o700)
    filename = "omni.exe" if os.name == "nt" else "omni"
    binary = Path("target/release") / filename
    archive = folder / ("omni-" + target() + ".zip")
    with ZipFile(archive, "x", ZIP_DEFLATED) as out:
        out.write(binary, filename)
        out.write("docs/deployment.md", "deployment.md")
    sha = hashlib.sha256(archive.read_bytes()).hexdigest()
    (folder / "SHA256SUMS").write_text(f"{sha}  {archive.name}\n")
    manifest = folder / "manifest.json"
    manifest.write_text(json.dumps(dict(target=target(), archive=archive.name, sha256=sha,
        revision=subprocess.check_output(["git", "rev-parse", "HEAD"], text=True).strip()), sort_keys=True))
    subprocess.run(["openssl", "pkeyutl", "-sign", "-rawin", "-inkey", private,
                    "-in", manifest, "-out", folder / "manifest.sig"], check=True)
    verify(folder, public)
    original = archive.read_bytes()
    archive.write_bytes(original + b"tamper")
    try:
        verify(folder, public)
    except ValueError as error:
        if str(error) != "bundle digest mismatch":
            raise
    else:
        raise RuntimeError("tamper was accepted")
    finally:
        archive.write_bytes(original)
    with tempfile.TemporaryDirectory() as tmp:
        with ZipFile(verify(folder, public)) as bundle:
            installed = Path(bundle.extract(filename, tmp))
        installed.chmod(0o700)
        subprocess.run(["cargo", "test", "--offline", "--locked", "-p", "omni-cli",
                        "--test", "lifecycle", "--test", "upload"], check=True,
                       env=dict(os.environ, OMNI_TEST_BINARY=str(installed.resolve())))
    print(target(), "verified native candidate", sha)


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("folder", type=Path)
    parser.add_argument("--public", type=Path, required=True)
    parser.add_argument("--private", type=Path)
    args = parser.parse_args()
    if args.private:
        subprocess.run(["cargo", "build", "--release", "--locked", "-p", "omni-cli"], check=True)
        build(args.folder, args.private, args.public)
    else:
        print(verify(args.folder, args.public))
