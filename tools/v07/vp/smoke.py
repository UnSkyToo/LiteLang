"""Exercise A33 candidate behavior before packaging. No speed judgments."""
import argparse
import json
import os
from pathlib import Path
import sys

sys.dont_write_bytecode = True
sys.path.insert(0, str(Path(__file__).resolve().parent))
from run import BASE, ROOT, Suite, streams
from bench import trial
from v06_measure.common import describe, execute, require


def exercise(args, base, report):
    suite = Suite(base, report, False, args.bin, args.toolchain)
    source = (ROOT / "examples/batch.lite").read_bytes()
    report.update(input=describe(source), trials=[], scope="candidate smoke only")
    for number in (0, 1):
        report["trials"].append(trial(suite, source, "B", number))
    for sample in report["trials"]:
        row = report["commands"][sample["batch"]["commands"][0]]
        data = json.loads(streams(row)[1])
        work = data["work"]
        require(all(work[k] == 1 for k in ("reads", "parses", "analyses"))
                and work["body_checks"] == 4, "repeated work or missing bodies")
    cli = base / "cli"
    cli.mkdir()
    path = cli / "batch.lite"
    path.write_bytes(source)
    row = suite.call(cli, [suite.exe, "check", path.name, "--json"], "legacy-check")
    code, raw, error = streams(row)
    legacy = json.loads(raw)
    require(code == 0 and not error and legacy["version"] == 1 and not legacy["diagnostics"],
            "default check v1")
    suite.cli(cli, ["check", path.name, "--no-gc"], "v2-check")
    path.write_bytes(source.replace(b"var total", b"let total"))
    data, _ = suite.cli(cli, ["check", path.name], "v2-check-negative", code=1)
    require(any(d["code"] == "E0201" for d in data["diagnostics"]), "wrong immutable diagnostic")
    row = suite.call(cli, [suite.exe, "check", path.name, "--json", "--json-version", "9"],
                     "invalid-version")
    require(row["exit"] == 2, "unsupported JSON version must fail")
    suite.stable()


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    for name in ("bin", "toolchain"):
        parser.add_argument("--" + name, type=lambda s: Path(s).resolve(strict=True), required=True)
    args = parser.parse_args()
    args.json = True
    os.environ["LITE_VERIFY_ROOT"] = str(BASE / "smoke")
    sys.exit(execute("smoke", args, exercise))
