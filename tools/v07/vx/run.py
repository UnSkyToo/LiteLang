"""A26 companion to V's frozen answer replay. X01–03 are external experiments."""
import argparse
from pathlib import Path
import sys

sys.dont_write_bytecode = True
sys.path.insert(0, str(Path(__file__).resolve().parent))
from trial import ROOT, Trial
from maintenance import history, publication, project, repair
from incremental import compare
from examples import binary, sort, trap
from editor import framing, session


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("mode", choices=["a26", "x01", "x02", "x03", "all"])
    parser.add_argument("--bin", type=Path, required=True)
    parser.add_argument("--source", type=Path, default=ROOT)
    parser.add_argument("--toolchain", type=Path, default=ROOT / "target/toolchain")
    parser.add_argument("--legacy", action="store_true", help="v0.6 rehearsal without batch")
    args = parser.parse_args()
    t = Trial(args)
    tests = {
        "a26": [history, publication, project, repair],
        "x01": [compare],
        "x02": [binary, sort, trap],
        "x03": [framing, session],
    }
    for group, cases in tests.items():
        if args.mode in (group, "all"):
            for case in cases:
                t.step(group, case)
    return t.finish()


if __name__ == "__main__":
    raise SystemExit(main())
