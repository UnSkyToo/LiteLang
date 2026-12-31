"""M0 archive substitution, lock confusion, and reproducible inventory checks."""
from pathlib import Path
import sys
from tempfile import TemporaryDirectory
import unittest

ROOT = Path(__file__).resolve().parents[3]
sys.path.insert(0, str(ROOT / "tools/v08"))
import baseline


class Baseline(unittest.TestCase):
    def test_published_identity(self):
        receipt = baseline.verify(ROOT / "dist")
        self.assertEqual(receipt["sources_sha256"],
                         "4691b007bcdc6088c20bb215faf0e3330b4f7a8c979e1282e2b3e4b0d7af9321")
        self.assertEqual(receipt["members"], {"reports": 5, "C0": 584, "samples": 10})
        self.assertEqual(receipt["files"], 1604)
        self.assertFalse(receipt["raw_history_audited"])

    def test_rust_reference_uses_the_complete_original_library(self):
        b0 = baseline.baseline()
        frozen = Path("tests/fixtures/v07/std")
        files = {f"std/{p.name}": baseline.describe(p.read_bytes()) for p in (ROOT / frozen).iterdir()}
        self.assertEqual(files, {k: v for k, v in b0.items() if k.startswith("std/")})
        self.assertEqual(len(files), 9)

    def test_cannot_substitute_a_real_but_different_release_artifact(self):
        sample = ROOT / "dist/lite-samples-0.7.0-windows-x64.zip"
        with self.assertRaisesRegex(ValueError, "unapproved archive"):
            baseline.archive(sample, baseline.PINS["C0"][1])

    def test_cannot_substitute_a_rebuilt_archive_or_use_workspace_as_fallback(self):
        parent = ROOT / "target/v08/G/negative"
        parent.mkdir(parents=True, exist_ok=True)
        with TemporaryDirectory(dir=parent) as tmp:
            here = Path(tmp)
            name = "lite-evidence-0.7.0-windows-x64.zip"
            (here / name).write_bytes((ROOT / "dist" / name).read_bytes())
            out = here / "out"
            with self.assertRaisesRegex(FileNotFoundError, "lite-0.7.0-windows-x64.zip"):
                baseline.verify(here, out)
            self.assertFalse(out.exists())
            # Even a well-formed, locally available ZIP cannot stand in for the kit.
            (here / "lite-0.7.0-windows-x64.zip").write_bytes((here / name).read_bytes())
            with self.assertRaisesRegex(ValueError, "unapproved archive"):
                baseline.verify(here, out)
            self.assertFalse(out.exists())


if __name__ == "__main__":
    unittest.main()
