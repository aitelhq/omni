"""Exercise offline verification with disposable release metadata."""
import hashlib
import json
from pathlib import Path
import subprocess
import tempfile
import unittest

from deploy.bundle import target, verify


class BundleTest(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.public = self.root / "public.pem"
        self.archive = self.root / ("omni-" + target() + ".zip")
        self.archive.write_bytes(b"candidate")
        sha = hashlib.sha256(self.archive.read_bytes()).hexdigest()
        self.sums = self.root / "SHA256SUMS"
        self.sums.write_text(f"{sha}  {self.archive.name}\n")
        self.manifest = self.root / "manifest.json"
        self.manifest.write_text(json.dumps(dict(target=target(), archive=self.archive.name,
                                                 sha256=sha, revision="a" * 40)))
        key = self.root / "test.pem"
        subprocess.run(["openssl", "genpkey", "-algorithm", "Ed25519", "-out", key], check=True)
        subprocess.run(["openssl", "pkey", "-in", key, "-pubout", "-out", self.public], check=True)
        subprocess.run(["openssl", "pkeyutl", "-sign", "-rawin", "-inkey", key,
                        "-in", self.manifest, "-out", self.root / "manifest.sig"], check=True)
        self.assertEqual(verify(self.root, self.public), self.archive)

    def test_changed_checksum_list(self):
        self.sums.write_text("0" * 64 + "  " + self.archive.name + "\n")
        with self.assertRaisesRegex(ValueError, "checksum list"):
            verify(self.root, self.public)

    def test_changed_manifest(self):
        self.manifest.write_bytes(self.manifest.read_bytes() + b" ")
        with self.assertRaises(subprocess.CalledProcessError):
            verify(self.root, self.public)

    def test_changed_archive(self):
        self.archive.write_bytes(b"modified")
        with self.assertRaisesRegex(ValueError, "bundle digest"):
            verify(self.root, self.public)
