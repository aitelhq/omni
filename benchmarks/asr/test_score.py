import unittest
from score import compare, distance, p95, score, units


class Metrics(unittest.TestCase):
    def setUp(self):
        self.samples = [
            dict(group=g, reference=t, sha256=g, files=[g])
            for g, t in [
                ("warmup", ""),
                ("ko", "가 나"),
                ("en", "a b"),
                ("mixed", "가 b"),
            ]
        ]
        self.rows = [
            dict(
                sha256=s["sha256"],
                text=s["reference"],
                first_ms=500,
                total_ms=1300,
                frames=16000,
                rss=123,
            )
            for s in self.samples
        ]

    def test_normalization(self):
        self.assertEqual(units("ko", "가  나!"), ["가", "나"])
        self.assertEqual(units("en", "It’s TEN-thirty."), ["its", "ten", "thirty"])
        self.assertEqual(units("mixed", "AI모델 １２"), ["ai", "모", "델", "12"])

    def test_edit_counts(self):
        self.assertEqual(distance("kitten", "sitting"), 3)
        self.assertEqual(distance([], "ab"), 2)
        self.assertEqual(distance("ab", []), 2)

    def test_nearest_rank(self):
        self.assertEqual(p95(range(1, 21)), 19)
        self.assertEqual(p95([4, 3, 1]), 4)

    def test_empty_and_partial(self):
        self.rows[1].update(text="", first_ms=None)
        self.rows[3]["text"] = "가"
        report = score(self.samples, self.rows)
        self.assertEqual(len(report["clips"]), 3)
        ko = report["summary"]["ko"]
        self.assertEqual(ko["error_pct"], 100)
        self.assertIsNone(ko["p95_first_ms"])
        self.assertEqual(ko["no_first_text"], 1)
        self.assertEqual(report["summary"]["mixed"]["error_pct"], 50)
        self.assertEqual(report["summary"]["mixed"]["missing_script"], 1)

    def test_pairing(self):
        for bad in (self.rows[:-1], self.rows[::-1], self.rows + self.rows):
            with self.assertRaises(ValueError):
                score(self.samples, bad)
        with self.assertRaises(ValueError):
            compare(
                self.samples,
                {"a": self.rows, "b": [dict(r, frames=42) for r in self.rows]},
            )

    def test_switch_pairing(self):
        control = [self.rows[0], self.rows[-1]]
        report = compare(self.samples, {"a": self.rows}, {"a": control})
        self.assertEqual(len(report["a"]["switch"]["clips"]), 1)
        with self.assertRaises(ValueError):
            compare(self.samples, {"a": self.rows}, {"a": control[:-1]})
