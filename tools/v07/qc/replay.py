"""Exercise the VO comparison routines and frozen query clients under a private QC root."""
import argparse
import os
from pathlib import Path
import sys
import tempfile
import traceback
from zipfile import ZipFile

ROOT = Path(__file__).resolve().parents[3]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("exe", type=Path)
    parser.add_argument("--baseline", type=Path, required=True)
    parser.add_argument("--quick", action="store_true")
    args = parser.parse_args()
    sys.dont_write_bytecode = True
    sys.path.insert(0, str(ROOT / "tools/v07/vo"))
    import run
    import cases

    folder = ROOT / "target/v07/QC/replay"
    folder.mkdir(parents=True, exist_ok=True)
    base = Path(tempfile.mkdtemp(prefix="run-", dir=folder))
    print(base, flush=True)
    old = args.baseline.resolve(strict=True)
    previous = run.load(old / "report.json")
    assert previous["state"] == "passed" and previous["mode"] == "baseline"
    exe = args.exe.resolve(strict=True)
    with ZipFile(run.OLD) as archive:
        assert archive.comment == b"5593cf467698a181062b552895796ebcf121ed67"
        for name in archive.namelist():
            if name.startswith(("tests/v05_queries/", "tests/fixtures/v04/")):
                archive.extract(name, base / "client")
            if name.startswith("selfhost/") and name.endswith((".lite", ".toml")):
                archive.extract(name, base / "five")
    assert run.inventory(base / "five/selfhost") == previous["five"]
    # Only static commands are run. Keep VO's unmodified case, call, output
    # and comparison functions. Never write in VO's own result directories.
    class Trial(run.Run):
        def __init__(self):
            self.root = base
            self.lite = exe
            self.args = argparse.Namespace(timeout=120)
            self.new = True
            self.old = old
            self.reference = {entry["id"]: entry for entry in previous["commands"]}
            self.env = {k: os.environ[k] for k in ("SystemRoot", "TMP", "TEMP") if k in os.environ}
            self.env["PATH"] = str(Path(self.env["SystemRoot"]) / "System32")
            self.log = dict(cases=[], commands=[], five=previous["five"], candidate=run.digest(exe),
                            scripts=run.scripts(), baseline=run.digest(old / "report.json"))

    t = Trial()
    for kind in ("check", "api"):
        for v in (1, 2):
            t.case(f"bad-{kind}-{v}", lambda r: cases.diagnostic(r, kind, v))
    t.case("sums-missing", lambda r: cases.sums(r, "missing"))
    t.case("sums-private", lambda r: cases.sums(r, "private"))
    t.case("construct", cases.construct)
    if not args.quick:
        for kind in ("check", "api"):
            for target in [*run.TARGETS, "all"]:
                for v in (1, 2):
                    t.case(f"five-{kind}-{target}-{v}", lambda r: cases.project(r, "five", kind, target, v))
    sys.path.insert(0, str(base / "client/tests/v05_queries"))
    from harness import Trial as Legacy, save
    import queries
    legacy = {}
    for name in sorted(n for n in dir(queries) if n.startswith("A2")):
        trial = Legacy(base / name, exe)
        try:
            getattr(queries, name)(trial)
        except Exception as error:
            trial.reproducer()
            (trial.root / "failure.txt").write_text(traceback.format_exc(), encoding="utf8")
            legacy[name] = str(error)[:300]
            print(name, legacy[name], flush=True)
        else:
            legacy[name] = "passed"
        save(trial.root / "commands.json", trial.log)
        save(base / "legacy.json", legacy)
    print("VO", len(t.log["cases"]), "legacy", len(legacy))
    return int("first_difference" in t.log or set(legacy.values()) != {"passed"})


if __name__ == "__main__":
    raise SystemExit(main())
