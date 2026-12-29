"""Run the control-flow regressions on a real native driver and inspect its MIR."""

import argparse
import json
from pathlib import Path
import shutil
import subprocess
import tempfile


HERE = Path(__file__).resolve().parent
WORK = HERE.parents[2] / "target/v06/control"
CASES = {
    "edges": (
        b"step 1\nbad 1 at 37\n"
        b"step 2\nadd 2\nbad 2 at 39\n"
        b"step 3\nadd 3\nok 42\n"
    ),
    "once": b"visit 1\nvisit 4\n",
    "callback": b"bad\nok 0\nok 42\n",
}


def require(condition, message):
    if not condition:
        raise AssertionError(message)


def check_edges(dump):
    """Check the receiver's loan on both sides of each failing operation."""
    ids = [i["identity"] for i in dump["instances"]]
    index, = [i["instance"] for i in ids if i["function"] == "Compute"]
    body, = [b for b in dump["bodies"] if b["instance"] == index]
    blocks = {b["block"]: b for b in body["blocks"]}
    code = body["code"]
    reserve, = [op for op in code if op["op"] == "Reserve" and op["role"] == "reserve"]
    calls = [b["term"] for b in blocks.values() if b["term"]["op"] == "TryCall"]
    step, = [t for t in calls if t["callee"]["name"] == "Step"]
    add, = [t for t in calls if t["callee"]["name"] == "Add"]
    require(add["out"] is None, "void success has an output")

    def follow(start, events, exit_op):
        seen = set()
        actions = []
        row = start
        while row not in seen:
            seen.add(row)
            block = blocks[row]
            for op in code[block["first"]:block["end"]]:
                if op.get("loan") == reserve["loan"]:
                    actions.append(op["op"])
            term = block["term"]
            if term["op"] != "Goto":
                require(actions == events and term["op"] == exit_op,
                        f"from {start} got {actions} then {term['op']}")
                if exit_op == "TryCall":
                    require(term == add, "success failed to reach Add")
                return
            row = term["target"]
        raise AssertionError(f"unexpected cycle from {start}")

    follow(step["err"], ["Cancel"], "Throw")
    follow(step["ok"], ["Activate"], "TryCall")
    follow(add["err"], ["EndLoan"], "Throw")
    follow(add["ok"], ["EndLoan"], "Return")


def build(native, directory, name, *flags):
    result = subprocess.run(
        [native, "build", "main.lite", "--no-gc", "--no-cache", "--json", "--json-version", "2", *flags],
        cwd=directory, capture_output=True, timeout=180,
    )
    (directory / f"{name}.json").write_bytes(result.stdout)
    (directory / f"{name}.err").write_bytes(result.stderr)
    result.check_returncode()
    record = json.loads(result.stdout)
    require(record["backend"] == "selfhost" and record["ok"], record)
    return directory / record["output"]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--native", required=True, type=Path)
    parser.add_argument("--linker", default="lld", choices=("lld", "msvc"))
    args = parser.parse_args()
    native = args.native.resolve(strict=True)
    WORK.mkdir(parents=True, exist_ok=True)
    stage = Path(tempfile.mkdtemp(prefix="control-", dir=WORK))
    print(stage, flush=True)
    for name, expected in CASES.items():
        directory = stage / name
        directory.mkdir()
        shutil.copyfile(HERE / f"{name}.lite", directory / "main.lite")
        if name == "edges":
            path = build(native, directory, "mir", "--emit", "mir", "--mir-opt", "off")
            check_edges(json.loads(path.read_bytes()))
        exe = build(native, directory, "build", "--linker", args.linker)
        result = subprocess.run([exe], cwd=directory, capture_output=True, timeout=15)
        (directory / "stdout").write_bytes(result.stdout)
        (directory / "stderr").write_bytes(result.stderr)
        require((result.returncode, result.stdout, result.stderr) == (42, expected, b""), result)
        print(f"{name} OK")


if __name__ == "__main__":
    main()
