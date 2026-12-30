"""Run VO's original build clients with their output isolated under D."""
import argparse
from pathlib import Path
import json
import shutil
import sys
import tempfile

sys.dont_write_bytecode = True
ROOT = Path(__file__).resolve().parents[3]
sys.path.insert(0, str(ROOT / "tools/v07/vo"))
import run
import cases
import driver


def main():
    p = argparse.ArgumentParser()
    p.add_argument("bin", type=Path, help="D's isolated C0-built project directory")
    p.add_argument("toolchain", type=Path)
    p.add_argument("--baseline", type=Path, required=True)
    p.add_argument("--timeout", type=int, default=300)
    p.add_argument("--plans", action="store_true")
    args = p.parse_args()
    args.mode = "candidate"
    run.OUT = ROOT / "target/v07/D/vo"
    run.OUT.mkdir(exist_ok=True, parents=True)
    args.source = Path(tempfile.mkdtemp(dir=run.OUT, prefix="snapshot-"))
    dest = args.source / "selfhost"
    shutil.copytree(args.bin / "src", dest / "src")
    shutil.copyfile(args.bin / "lite.toml", dest / "lite.toml")
    r = run.Run(args)
    r.prepare()
    for label, opts in (("legacy", ""), ("v2", run.V2), ("default", driver.BUILD)):
        r.case("build-" + label, lambda client: driver.build(client, cases.execute, opts))
    r.case("rebind", cases.rebind)
    if args.plans:
        for size in ("five", "six"):
            r.case("plan-" + size, lambda client: driver.plan(client, size))
    r.finish()
    assert r.log["state"] == "passed", r.root
    for module in ("first", "other"):
        path = r.root / "rebind" / module / ".lite/main/instances.json"
        decls = [row["declaration"] for row in json.loads(path.read_bytes()) if row["called"]]
        assert decls == ["Main", module + ".Read"], decls
    print("passed", r.root)


if __name__ == "__main__":
    main()
