"""Run the expression fixtures with a freshly built native.exe in an x64 developer shell."""

import argparse
import json
from pathlib import Path
import shutil
import subprocess
import tempfile


HERE = Path(__file__).resolve().parent
WORK = HERE.parents[2] / "target/v06/expr"
CASES = {
    "handoff": [
        ([], 42, b"step\ntake mode 0\n"),
        (["x"], 11, b"step\n"),
        (["x", "x"], 12, b"step\ntake mode 2\n"),
    ],
    "order": [([], 42, b"advanced 12\nadvanced 13\nadvanced 15\n22 28\n")],
    "optional": [([], 42, b"mark 0\nmark 22\nmark 1\n")],
}


def require(condition, message):
    if not condition:
        raise AssertionError(message)


def invoke(directory, label, command, status=0):
    result = subprocess.run(command, cwd=directory, capture_output=True, timeout=120)
    for suffix, data in [("stdout", result.stdout), ("stderr", result.stderr)]:
        (directory / f"{label}.{suffix}").write_bytes(data)
    (directory / f"{label}.json").write_text(
        json.dumps({"argv": list(map(str, command)), "status": result.returncode}),
        encoding="utf-8",
    )
    require(result.returncode == status and not result.stderr, f"{label} failed, see {directory}")
    return result.stdout


def check_handoff(graph):
    # Follow actual CFG edges, independent of physical block ordering.
    run, = [i["identity"]["instance"] for i in graph["instances"] if i["identity"]["function"] == "Run"]
    body, = [b for b in graph["bodies"] if b["instance"] == run]
    blocks = {b["block"]: b for b in body["blocks"]}

    def trace(start):
        code, seen = [], set()
        while start not in seen:
            seen.add(start)
            block = blocks[start]
            code.extend(body["code"][block["first"]:block["end"]])
            term = block["term"]
            if term["op"] != "Goto":
                return code, term
            start = term["target"]
        raise AssertionError("unexpected cycle in Run")

    prefix, step = trace(body["entry"])
    require(step["op"] == "TryCall" and step["callee"]["name"] == "Step", "step order")
    pending, = [op for op in prefix if op["role"] == "pending_move"]
    slot = pending["out"]["local"]
    require(pending["op"] == "Assign" and pending["args"][0]["mode"] == "move", "pending owner")
    reservation = [op for op in prefix if op["op"] == "Reserve"][-1]
    require(reservation["instruction"] < pending["instruction"], "reserve receiver before args")

    def releases(code):
        return [op for op in code if op["op"].startswith("Release") and op["args"][0]["place"]["local"] == slot]

    def events(code):
        return [op["op"] for op in code if op.get("loan") == reservation["loan"]]

    failed, thrown = trace(step["err"])
    require(thrown["op"] == "Throw" and events(failed) == ["Cancel"], "step failure cancellation")
    require(len(releases(failed)) == 1, "caller must clean pending owner exactly once")
    ready, take = trace(step["ok"])
    require(not releases(ready) and not events(ready), "premature transfer cleanup or activation")
    require(take["op"] == "TryCall" and take["callee"]["name"] == "Take", "missing Take")
    first = take["args"][0]
    require(first["mode"] == "move" and first["place"]["local"] == slot, "wrong owner at entry")
    failed, thrown = trace(take["err"])
    require(thrown["op"] == "Throw" and events(failed) == ["Cancel"], "Take failure cancellation")
    success, ret = trace(take["ok"])
    require(ret["op"] == "Return" and events(success) == ["Activate", "EndLoan"], "receiver activation")
    require(not releases(failed + success), "caller released transferred owner")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--native", required=True, type=Path)
    native = parser.parse_args().native.resolve(strict=True)
    WORK.mkdir(parents=True, exist_ok=True)
    directory = Path(tempfile.mkdtemp(prefix="trial-", dir=WORK))
    print(directory, flush=True)
    for name, cases in CASES.items():
        source = shutil.copy2(HERE / f"{name}.lite", directory)
        build = [native, "build", source, "--json", "--no-cache", "--no-gc"]
        if name == "handoff":
            result = json.loads(invoke(directory, "graph", [*build, "--emit", "mir"]))
            check_handoff(json.loads(Path(result["output"]).read_bytes()))
        result = json.loads(invoke(directory, name, [*build, "--linker", "lld"]))
        for args, status, expected in cases:
            label = f"{name}-{len(args)}"
            actual = invoke(directory, label, [result["output"], *args], status)
            require(actual == expected, f"{label}: {actual!r} != {expected!r}")
            print(f"PASS {label}")

    rejected = directory / "moved.lite"
    source = (HERE / "handoff.lite").read_bytes()
    rejected.write_bytes(source.replace(b"return result[0];", b"return pending.Count;"))
    bad = [native, "build", rejected, "--json", "--no-cache", "--no-gc"]
    result = json.loads(invoke(directory, "moved", bad, 1))
    codes = [d["code"] for d in result["diagnostics"]]
    require("E0205" in codes and not result.get("output"), "moved builder must block publication")
    print("PASS moved")


if __name__ == "__main__":
    main()
