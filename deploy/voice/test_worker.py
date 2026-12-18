import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

import numpy as np

from .worker import clean, extract


class Quality(unittest.TestCase):
    def test_invalid_signals(self):
        noise = np.random.default_rng(0).normal(0, 2000, 64000).astype("<i2")
        for reason, pcm in [
            ("duration", bytes(95998)),
            ("duration", bytes(384002)),
            ("low signal", bytes(128000)),
            ("low signal", (noise // 100).tobytes()),
            ("clipping", b"\xff\x7f" * 64000),
            ("low dynamics", noise.tobytes()),
            ("insufficient speech", noise[:8000].tobytes() + bytes(112000)),
        ]:
            with (
                self.subTest(reason=reason),
                self.assertRaisesRegex(ValueError, reason),
            ):
                clean(pcm, 16000, 1)

    def test_speech_fraction_and_stereo(self):
        data = np.random.default_rng(7).normal(0, 2500, 192000).astype("<i2")
        data[0:24000] = 0
        stereo = np.repeat(data, 2).tobytes()
        with patch("webrtcvad.Vad.is_speech", side_effect=[True] * 119 + [False] * 81):
            with self.assertRaisesRegex(ValueError, "insufficient speech"):
                clean(stereo, 48000, 2)
        with patch("webrtcvad.Vad.is_speech", side_effect=[True] * 120 + [False] * 80):
            self.assertEqual(len(clean(stereo, 48000, 2)), 64000)

    def test_corrupt_weights_fail_before_native_load(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "weights"
            path.write_bytes(b"corrupt")
            with self.assertRaisesRegex(ValueError, "checksum"):
                extract(path, "0" * 64, None)
