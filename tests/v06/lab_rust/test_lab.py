"""Fast protocol checks, independent of the native lab and participant answers."""
import json
from pathlib import Path
import runpy
import unittest

ROOT = Path(__file__).resolve().parents[3]
lab = runpy.run_path(str(ROOT / "tools/v06_lab_rust.py"))


class Protocol(unittest.TestCase):
    def test_each_fault_is_local_and_only_why_differs(self):
        for q, file in lab["FILES"].items():
            with self.subTest(q=q):
                source = (ROOT / file).read_text("utf-8")
                faulty, snippet = lab["mutate"](q, source)
                self.assertNotEqual(faulty, source)
                self.assertEqual(faulty.count(snippet), 1)
                prefix, suffix = faulty.split(snippet)
                self.assertTrue(source.startswith(prefix) and source.endswith(suffix))
                evidence = {"code": "本地依据"}
                data = lab["visible"](q, snippet, [{"diagnostics": []}, evidence])
                plain, why = [json.loads(data[key]) for key in ("plain", "why")]
                self.assertEqual(why.pop("why"), evidence)
                self.assertEqual(plain, why)
                self.assertEqual(plain["editable"], snippet)
                for raw in data.values():
                    self.assertTrue(raw.endswith(b"}\n"))
                    self.assertEqual(lab["encode"](json.loads(raw)), raw)

    def test_exactly_one_local_replacement(self):
        answer = dict(before="alpha", after="β", diagnosis="name", proof="location")
        self.assertEqual(lab["patch"]("alpha + b", answer), "β + b")
        for override in ({"before": ""}, {"before": "aa"}, {"before": "outside"}, {"proof": ""},
                         {"after": "alpha"}, {"after": None}, {"diagnosis": 5}, {"path": "other"}):
            with self.subTest(override=override), self.assertRaises(ValueError):
                lab["patch"]("alpha + aaa", {**answer, **override})
        with self.assertRaises(ValueError):
            json.loads('{"after":"x","after":"y"}', object_pairs_hook=lab["unique_fields"])

    def test_same_length_semantic_edit(self):
        first, second = lab["ORIGINAL"], lab["EDIT"]
        self.assertEqual(len(first), len(second))
        self.assertEqual(sum(a != b for a, b in zip(first, second)), 1)
        self.assertIn(b"return a;", first)
        self.assertIn(b"return b;", second)
        self.assertIn(b"Pick(42, 43)", first)


if __name__ == "__main__":
    unittest.main()
