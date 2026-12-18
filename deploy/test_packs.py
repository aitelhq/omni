import hashlib
from dataclasses import replace
from pathlib import Path
import subprocess
import tempfile
import unittest
from unittest.mock import patch

from . import packs
from .recover import plan
from .test_reconcile import snapshot


class Packs(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name) / "store"
        self.source = Path(tmp.name) / "input"
        catalog = {
            key: replace(
                packs.ASR,
                revision=key * 40,
                size=1,
                sha256=hashlib.sha256(key.encode()).hexdigest(),
            )
            for key in ("a", "b")
        }
        self.enterContext(patch.dict(packs.CATALOG, catalog))
        self.enterContext(patch.object(packs, "check_host"))
        self.probe = self.enterContext(patch.object(packs, "probe"))
        self.install("a")

    def install(self, key, data=None):
        self.source.write_bytes(data if data is not None else key.encode())
        return packs.switch(self.root, "asr", None, key=key, source=self.source)

    def current(self):
        pack, file = packs.active(self.root, "asr")
        packs.verify(file, pack)
        return pack.revision[0], file.read_bytes()

    def test_switch_reinstall_and_rollback(self):
        self.install("b")
        self.install("b")
        self.assertEqual(self.current(), ("b", b"b"))
        self.source.unlink()
        packs.switch(self.root, "asr", None)
        self.assertEqual(self.current(), ("a", b"a"))
        self.assertEqual(packs.selection(self.root, "asr")["previous"], "b")

    def test_reject_before_probe(self):
        self.probe.reset_mock()
        for key, data in [
            ("b", b""),
            ("b", b"c"),
            ("diarization", None),
            ("../a", None),
        ]:
            with self.assertRaises(ValueError):
                self.install(key, data)
        with patch("shutil.disk_usage") as space:
            space.return_value.free = 1 << 20
            with self.assertRaisesRegex(ValueError, "disk"):
                self.install("b")
        self.probe.assert_not_called()
        self.assertEqual(self.current(), ("a", b"a"))

    def test_probe_failure_and_corrupt_rollback(self):
        self.probe.side_effect = subprocess.CalledProcessError(1, "probe")
        with self.assertRaises(subprocess.CalledProcessError):
            self.install("b")
        self.assertEqual(self.current(), ("a", b"a"))
        self.probe.side_effect = None
        self.install("b")
        (self.root / packs.CATALOG["a"].sha256).write_bytes(b"x")
        with self.assertRaisesRegex(ValueError, "checksum"):
            packs.switch(self.root, "asr", None)
        self.assertEqual(self.current(), ("b", b"b"))

    def test_failed_pointer_publish(self):
        self.install("b")
        with patch.object(Path, "replace", side_effect=OSError("full")):
            with self.assertRaises(OSError):
                packs.switch(self.root, "asr", None)
        self.assertEqual(self.current(), ("b", b"b"))
        self.assertFalse(any(p.is_dir() for p in self.root.iterdir()))

    def test_recovery_uses_selected_revision(self):
        key = "diarization-initial"
        job = plan(snapshot(), pack=key)[0]["job"]
        self.assertEqual(job["model"], packs.CATALOG[key].model)
        with self.assertRaises(ValueError):
            plan(snapshot(), ["ko"], pack=key)
