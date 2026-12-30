"""Replay VP evidence and challenge the A33 judge. No compiler runs.

python -I -B tools/v07/vp/controls.py BASELINE_REPORT MATRIX_REPORT
"""
import argparse
import copy
import json
import os
from pathlib import Path
import sys

sys.dont_write_bytecode = True
sys.path.insert(0, str(Path(__file__).resolve().parent))
from run import BASE, expect
from bench import PLAN, compare, facts, summarize
from matrix import ENTRY, check
from v06_debug import FAULTS, oracle
from v06_measure.common import Failure, execute, file_info, require


def reject(report, reason, validate, *args):
    try:
        validate(*args)
    except Failure as error:
        require(str(error) == reason, f"wrong rejection: {error}")
        report["rejected"].append(reason)
    else:
        raise Failure(f"false pass: {reason}")


def replay_baseline(report, data):
    require(data["operation"] == "baseline" and data["plan"] == PLAN and
            len(data["rounds"]) == PLAN["rounds"], "wrong baseline plan")
    recalculated = {}
    summarize(data["rounds"], recalculated)
    require(data["summary"] == recalculated["summary"] and data["review"] == recalculated["review"],
            "summary differs from samples")
    for trial in data["rounds"]:
        for name in ("A", "A2"):
            answers = []
            for task in ("definition", "type", "ownership"):
                index, = trial[name][task]["commands"]
                row = data["commands"][index]
                require(row["phase"] == task and row["exit"] == 0, "wrong command")
                answers.append(json.loads(Path(row["stdout"]).read_bytes())["result"])
            facts(answers)
    report["replayed_queries"] = PLAN["rounds"] * 2 * 3
    for key, reason in enumerate(("definition target", "type or dispatch", "mutable access")):
        wrong = copy.deepcopy(answers)
        if key == 0:
            wrong[0]["symbol"]["definition"]["start"] += 1
        elif key == 1:
            wrong[1]["dispatches"] = []
        else:
            wrong[2]["ownership"]["argument_mode"] = "read"
        reject(report, reason, facts, wrong)

    # Synthetic differences test decision boundaries only. Never enter measured samples.
    values = [100_000_000] * PLAN["rounds"]
    for expected, right in [("within", [125_000_000] * 12), ("excess", [125_000_001] * 12),
                            ("uncertain", [100_000_000, 150_000_000] * 6)]:
        require(compare(values, right, "time_ns")["status"] == expected, expected)
    fake = [{"A": {"build": {"time_ns": 100_000_000}},
             "A2": {"build": {"time_ns": 155_000_000}},
             "B": {"build": {"time_ns": 100_000_000}, "single": {"time_ns": 1, "peak_bytes": 1},
                   "batch": {"time_ns": 1, "peak_bytes": 1}}} for _ in values]
    for trial in fake:
        for name in ("A", "A2"):
            trial[name]["single"] = trial["B"]["single"]
    result = {}
    summarize(fake, result)
    require(result["review"] == ["build.time_ns:control"] and
            result["summary"]["build.time_ns"]["A_vs_B"]["status"] == "unstable control, no ranking",
            "unstable control accepted")
    report["synthetic_budget_checks"] = 4


def replay_matrix(report, data):
    require(data["operation"] in ("matrix", "reference", "dprobe"), "expected matrix")
    report["matrix_operation"] = data["operation"]
    loaded = 0
    for entry in data["builds"]:
        files = {k: Path(meta["path"]) for k, meta in entry["files"].items()}
        for k, path in files.items():
            require(file_info(path) == entry["files"][k], "changed " + k)
        if entry["symbols"]:
            evidence = check(files, data["sources"], ENTRY, entry["mode"], entry["linker"])
            require(json.loads(json.dumps(evidence)) == entry["decoded"], "decoded PDB changed")
            loaded += 1
    rows = [r for r in data["commands"] if r["phase"] in ("standalone", "with-symbols")]
    require(len(rows) == 324 and loaded == 6, "matrix coverage")
    for i, row in enumerate(rows):
        case = i % (len(FAULTS) + 1)
        require(row["argv"][1:] == ["x"] * case, "wrong fault case")
        expect(row, *oracle(case))
    report.update(replayed_images=loaded, replayed_runs=len(rows))


def main(args, base, report):
    report.update(rejected=[], baseline=file_info(args.baseline), matrix=file_info(args.matrix))
    for path, replay in ((args.baseline, replay_baseline), (args.matrix, replay_matrix)):
        data = json.loads(path.read_bytes())
        require(data["ok"] and data["status"] == "passed", "failed evidence")
        replay(report, data)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("baseline", type=Path)
    parser.add_argument("matrix", type=Path)
    args = parser.parse_args()
    args.json = True
    os.environ["LITE_VERIFY_ROOT"] = str(BASE / "controls")
    sys.exit(execute("controls", args, main))
