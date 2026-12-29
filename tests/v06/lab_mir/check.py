"""Recheck recorded control graphs and ensure the A31 judge catches counterexamples.

python -I tests/v06/lab_mir/check.py target/v06/labmir/rehearsal
Only reads initial inputs and control-*/ evidence. Never opens participant files.
"""
import argparse
import json
from pathlib import Path
import runpy


LAB = runpy.run_path(str(Path(__file__).resolve().parents[3] / "tools/v06_lab_mir.py"))
ORACLE = LAB["ORACLE"]
read, check = LAB["read"], LAB["require"]


def rejected(fn, *args):
    try:
        fn(*args)
    except ValueError:
        return
    raise AssertionError(f"unexpected acceptance by {fn.__name__}")


def editing():
    change = LAB["change"]
    trial = dict(diagnosis="unit", before="a", after="", proof="unit")
    check(change("界a", LAB["encode"](trial)) == "界", "empty replacement")
    for src in ["aa", "b"]:
        rejected(change, src, LAB["encode"](trial))
    for override in [dict(before=""), dict(after="a"), dict(proof=""), dict(after=1), dict(extra="")]:
        rejected(change, "a", LAB["encode"](trial | override))
    rejected(change, "a", b'{"before":"a","before":"a","after":"","diagnosis":"x","proof":"x"}')


def check_graph(n, graph):
    verify = ORACLE["VERIFY"][n]
    verify(graph)
    if n == 4:
        params = graph["callbacks"][0]["abi"]["params"]
        params[1], params[2] = params[2], params[1]
        rejected(verify, graph)
        params[1], params[2] = params[2], params[1]
        call = next(k["term"] for b in graph["bodies"] for k in b["blocks"]
                    if "indirect" in k["term"].get("callee", {}))
        call["ok"], call["err"] = call["err"], call["ok"]
    else:
        name, op, replacement = {
            2: ("Compute", "Cancel", "EndLoan"),
            3: ("Run", "Release", "End"),
            5: ("Main", "Root", "End"),
        }[n]
        b = ORACLE["body"](graph, name)
        inst = next(i for i in b["code"] if i["op"] == op and
                    (n != 5 or b["locals"][ORACLE["local"](i)]["storage"] == "temp"))
        inst["op"] = replacement
    rejected(verify, graph)


def control(base, controls, n):
    initial = base / str(n) / "initial"
    LAB["validate_rejection"](initial, n)
    common = read(base / str(n) / "plain/input.json")
    why = read(base / str(n) / "why/input.json")
    page = why.pop("同一用例在正常新端的只读局部依据")
    raw = (initial / "query/stdout").read_bytes()
    check(common == why and page == json.loads(raw) and len(raw) <= 4096, "unequal inputs or invalid evidence")
    dirs = list(controls.glob(f"control-{n}-*"))
    check(dirs, f"missing control {n}")
    for d in dirs:
        check(read(d / "environment.json")["native"] == read(initial / "inputs.json")["reference"],
              "different reference binary")
        results = read(d / "behavior.json")
        check(results["status"] == "passed" and len(results["runs"]) == {2: 24, 3: 8, 4: 16, 5: 8}[n],
              f"incomplete {d}")
        graphs = list((d / "selfhost").glob("*/graph/build/stdout"))
        check(len(graphs) == (2 if n == 4 else 1), f"missing graph in {d}")
        for build in graphs:
            check_graph(n, read(Path(read(build)["output"])))
        for run in results["runs"]:
            path = d / run["log"]
            expected = read(path / "expected.json")
            check(read(path / "run.json")["exit"] == expected["exit"]
                  and (path / "stdout").read_bytes() == expected["stdout"].encode(), f"changed run {path}")
            raw = (path / "stderr").read_bytes()
            if expected["probe"]:
                args = expected["releases"], expected["gc"]
                ORACLE["probe"](raw, *args)
                rejected(ORACLE["probe"], raw[:-3] + b"1\r\n", *args)
                if expected["gc"]:
                    rejected(ORACLE["probe"], raw.split(b"\n", 1)[1], *args)
            else:
                check(not raw, "unexpected stderr")
        print(n, d, "control and counterexamples passed")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", type=Path)
    parser.add_argument("--controls", type=Path, help="separate control run directory")
    args = parser.parse_args()
    editing()
    for n in LAB["CASES"]:
        control(args.directory, args.controls or args.directory, n)
