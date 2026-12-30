"""V independent test-side driver. Python 3.11+, Windows x64."""
import argparse
from pathlib import Path
import sys

sys.dont_write_bytecode = True
sys.path.insert(0, str(Path(__file__).resolve().parent))
from evidence import Audit, BASE, ROOT
import history


def main():
    sys.stdout.reconfigure(encoding="utf8")
    p = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    p.add_argument("mode", choices=["controls", "baseline", "variant", "numeric", "history",
                                    "protocol", "minima", "language", "abi", "diff", "replay", "reduce",
                                    "maintenance", "clients", "old-clients", "equivalent", "edits",
                                    "witness", "compare", "smoke", "full"])
    p.add_argument("--raw", type=lambda s: Path(s).resolve())
    p.add_argument("--pair", nargs=2, type=lambda s: Path(s).resolve())
    for option, default in (("bin", None), ("source", ROOT), ("archive", BASE),
                            ("reference", ROOT / "target/release"), ("toolchain", ROOT / "target/toolchain"),
                            ("case", None)):
        p.add_argument("--" + option, type=lambda s: Path(s).resolve(), default=default)
    p.add_argument("--mutation", choices=["none", "first", "second"], default="none")
    p.add_argument("--compiler", choices=["lite", "native"], default="lite")
    args = p.parse_args()
    if (args.mode in ("controls", "baseline", "compare", "old-clients")) != (args.bin is None):
        p.error("supply --bin for candidate runs only")
    if args.raw and args.mode != "equivalent":
        p.error("--raw requires equivalent")
    if (args.mode == "compare") != bool(args.pair):
        p.error("compare requires --pair C2.json C3.json")
    if (args.mode in ("replay", "reduce")) != (args.case is not None):
        p.error("supply --case for replay or reduce only")
    if args.mutation != "none" and args.mode != "variant":
        p.error("only variant can use --mutation")
    if args.compiler != "lite" and args.mode not in ("variant", "witness", "reduce", "replay"):
        p.error("only variant, witness, reduce and replay use --compiler")
    a = Audit(args)
    if not a.step("freeze", a.prepare):
        return a.finish()
    if args.mode in ("baseline", "old-clients"):
        if a.step("packages", lambda: history.historical_inputs(a)):
            if args.mode == "old-clients":
                from suites import clients
                a.step("CLI-clients", lambda: clients(a))
            else:
                a.step("five", lambda: history.previous(a, a.bin, "wire"))
    elif args.mode == "compare":
        from compare import compare
        a.step("artifacts", lambda: compare(a))
    else:
        from checks import schedule
        a.step("schedule", lambda: schedule(a))
    a.step("identities", a.recheck)
    return a.finish()


if __name__ == "__main__":
    sys.exit(main())
