"""R2 test only. Build a new checker for one immutable snapshot and project
both isolated producers with the shared independent v1 protocol validator."""
import argparse
from collections import Counter
from hashlib import sha256
import json
import os
import re
from pathlib import Path
import shutil
import subprocess
import sys
import zlib

ROOT = Path(__file__).resolve().parents[3]
sys.dont_write_bytecode = True
sys.path.insert(0, str(ROOT / "tests/checker"))
from protocol.compare import difference, project, summary_difference
from protocol.suite import inventory, project_cases
from protocol.verify import validate

# The minimum signed literal has a typed magnitude with no independent
# positive int value. Ordinary unary minus checks a real int operand.
MINIMUM = (b"int Id(int x) { return x; }\n"
           b"int Main() {\n"
           b"    let a = Some(-2147483648);\n"
           b"    let b = Id(-0002147483648);\n"
           b"    let c = -2147483647;\n"
           b"    return -42;\n}\n")
WANTED = [(b"2147483648", ""), (b"0002147483648", ""), (b"2147483647", "int"), (b"42", "int")]

# Once the snapshot exists, it owns all installed fields. Either failing
# initializer must drop that same snapshot once, before any outer owner.
UPDATE = (b"enum Fault { Failed }\n"
          b"type Pair { string A; string B; }\n"
          b"string Read(bool fail) throws Fault {\n"
          b"    if (fail) { throw Fault.Failed; }\n"
          b"    return \"ok\";\n}\n"
          b"Pair Update(Pair pair) throws Fault {\n"
          b"    return pair with { A = Read(false)?, B = Read(true)? };\n}\n"
          b"int Main() {\n"
          b"    return match (Update(Pair(\"a\", \"b\"))) { Ok(_) => 1, Err(_) => 0 };\n}\n")


def save(file, data):
    file.write_text(json.dumps(data, ensure_ascii=False, indent=2) + "\n", encoding="utf8")


def digest(file):
    return sha256(file.read_bytes()).hexdigest()


def run(log, cmd, cwd, env):
    log.mkdir()
    save(log / "command.json", {"argv": list(map(str, cmd)), "cwd": str(cwd)})
    with (log / "stdout").open("wb") as out, (log / "stderr").open("wb") as err:
        p = subprocess.run(cmd, cwd=cwd, env=env, stdin=subprocess.DEVNULL, stdout=out, stderr=err, timeout=600)
    (log / "exit").write_text(str(p.returncode))
    assert p.returncode == 0 and not (log / "stderr").stat().st_size, log
    return log / "stdout"


def check_runtime(folder, src, env, config):
    """A preexisting owner survives both partial failures and success."""
    compiler = folder / "c0/native.exe"
    flags = ["--profile", "dev", "--no-gc", "--no-cache", "--reproducible",
             "--linker", "lld", "--json", "--json-version", "2"]
    build_env = env | dict(LITE_TOOLCHAIN=config["toolchain"], LIB=config["lib"],
                           PATH=env["SystemRoot"] + "\\System32")
    output = run(folder / "compile-native", [compiler, "build", "--project", "lite.toml", "--target",
                 "native", "--locked", *flags], src, build_env)
    native = folder / "built/native.exe"
    native.parent.mkdir()
    shutil.copyfile(json.loads(output.read_bytes())["output"], native)
    text = """enum Fault { Failed }
type Pair { List<int> A; List<int> B; }
List<int> Read(int index, int fail) throws Fault {
    if (index == fail) { throw Fault.Failed; }
    return [index];
}
Pair Update(Pair pair, int fail) throws Fault {
    return pair with { A = Read(1, fail)?, B = Read(2, fail)? };
}
int Main() {
    let old = Pair([10], [20]);
    let status = match (Update(old, FAIL)) {
        Ok(next) => next.A[0] * 10 + next.B[0],
        Err(_) => 99
    };
    if (old.A[0] != 10 || old.B[0] != 20) { return 1; }
    return status;
}
"""
    for index, expected in ((1, 99), (2, 99), (0, 12)):
        work = folder / f"run-{index}"
        work.mkdir()
        (work / "main.lite").write_bytes(text.replace("FAIL", str(index)).encode())
        build = run(work / "build", [native, "build", "main.lite", "--test-runtime", *flags], work, build_env)
        exe = json.loads(build.read_bytes())["output"]
        save(work / "expected.json", dict(exe=exe, exit=expected, live=0, lists=2 + (index - 1 if index else 2)))
        result = subprocess.run([exe], cwd=work, env=env | {"LITE_TEST_LIST": "1"},
                                capture_output=True, timeout=30)
        (work / "stdout").write_bytes(result.stdout)
        (work / "stderr").write_bytes(result.stderr)
        (work / "exit").write_text(str(result.returncode))
        assert not result.stdout and result.returncode == expected, work
        counts, allocations = result.stderr.decode("ascii").splitlines()
        assert re.fullmatch(r"lite:alloc calls=[1-9]\d* live=0", allocations), allocations
        m = re.fullmatch(r"lite:list copies=(\d+) retains=(\d+) releases=(\d+)", counts)
        assert m and int(m[3]) - int(m[2]) == (index + 1 if index else 4), counts
        print(index, result.returncode, counts, allocations, flush=True)


def setup(folder, config, base):
    src = folder / "snapshot"
    src.mkdir()
    shutil.copytree(base / "src", src / "src")
    shutil.copyfile(base / "lite.toml", src / "lite.toml")
    save(folder / "inputs.json", {p.relative_to(src).as_posix(): digest(p) for p in src.rglob("*") if p.is_file()})
    tmp = folder / "tmp"
    tmp.mkdir()
    env = dict(SystemRoot=os.environ["SystemRoot"], PATH="", TEMP=str(tmp), TMP=str(tmp))
    tools = Path(config["toolchain"])
    kit = folder / "c0"
    kit.mkdir()
    shutil.copyfile(tools.parent / "native.exe", kit / "native.exe")
    shutil.copyfile(tools.parent / "L0.txt", src / "lite.toolchain.lock")
    ref = folder / "reference/checker-reference.exe"
    checker = folder / "candidate/checker.exe"
    ref.parent.mkdir()
    checker.parent.mkdir()
    shutil.copyfile(ROOT / "target/release/checker-reference.exe", ref)
    flags = ["build", "--project", "lite.toml", "--target", "checker", "--no-gc", "--locked",
             "--no-cache", "--profile", "dev", "--reproducible", "--linker", "lld", "--json", "--json-version", "2"]
    built = run(folder / "compile", [kit / "native.exe", *flags], src,
                env | dict(LITE_TOOLCHAIN=str(tools), LIB=config["lib"], PATH=env["SystemRoot"] + "\\System32"))
    result = json.loads(built.read_bytes())
    shutil.copyfile(result["output"], checker)
    assert digest(checker) == result["sha256"]["exe"]
    save(folder / "tools.json", {p.name: digest(p) for p in (kit / "native.exe", checker, ref)})
    return src, [checker, ref], env


def compare(folder, label, a, b, errors):
    if a == b:
        return
    left, right = (zlib.decompress(x).splitlines() for x in (a, b))
    diff = difference(left, right)
    detail = {"first": diff, "left_count": len(left), "right_count": len(right)}
    # Preserve every differing event. This index is only for diagnosis.
    # The ordered comparison above also catches equal multisets.
    minus, plus = Counter(left), Counter(right)
    for side, extra in (("left", minus - plus), ("right", plus - minus)):
        rows = [json.loads(v) for v in extra.elements()]
        save(folder / f"{label}-{side}.json", rows)
        detail[side] = dict(Counter(r["event"] for r in rows))
    save(folder / f"{label}.json", detail)
    errors.append(label)
    print(label, detail["left"], detail["right"], diff["first_fields"], flush=True)


def check_case(folder, name, args, files, inputs, tools, env, singles):
    work = folder / name
    work.mkdir()
    errors = []
    summaries = []
    sides = []
    for exe in tools:
        side = exe.stem
        output = work / side
        output.mkdir()
        cwd = output / "inputs"
        cwd.mkdir()
        for path, raw in files.items():
            file = cwd / path
            file.parent.mkdir(parents=True, exist_ok=True)
            file.write_bytes(raw)
        detail = run(output / "detail", [exe, *args], cwd, env)
        count = run(output / "count", [exe, *args, "--count-only"], cwd, env)
        assert all((cwd / path).read_bytes() == raw for path, raw in files.items())
        with detail.open("rb") as stream:
            rows, summary = validate(stream, inputs, 0, count_only=False, no_gc=True, library=False)
        with count.open("rb") as stream:
            _, other = validate(stream, inputs, 0, count_only=True, no_gc=True, library=False)
        assert summary == other
        summaries.append(summary)
        if name == "minimum":
            for raw, expected in WANTED:
                at = MINIMUM.index(raw)
                row, = [r for r in rows if r["event"] == "Expression" and r["start"] == at
                        and r["end"] == at + len(raw)]
                if (row["type"], row["role"], row["expected"], row["status"]) != ("int", "value", expected, "known"):
                    errors.append([side, raw.decode(), expected, row])
        if name == "with":
            origin = UPDATE.index(b"pair with")
            cleanup = [r for r in rows if r["event"] == "Cleanup" and r["exit"] == "propagate"]
            expected = []
            for call in (b"Read(false)?", b"Read(true)?"):
                at = UPDATE.index(call)
                expected.append(dict(event="Cleanup", exit="propagate", file="main.lite", targets=["main"],
                    start=at, end=at + len(call), ordinal=0, owner="caller", action="drop",
                    path=f"$temp[{origin}..{origin + 4}]", origin=dict(file="main.lite", start=origin, end=origin + 4)))
            if cleanup != expected:
                errors.append([side, "partial snapshot", expected, cleanup])
        projected = {}
        for target in inputs.targets:
            lines, counts = project(rows, target)
            data = zlib.compress(b"\n".join(lines), 1)
            projected[target] = data
            if len(inputs.targets) == 1:
                singles[side, target] = data
            else:
                compare(work, f"{side}-{target}-single-vs-all", singles[side, target], data, errors)
            save(output / f"{target}.json", dict(counts=counts, digest=sha256(data).hexdigest()))
            del lines
        del rows
        sides.append(projected)
    diff = summary_difference(*summaries)
    if diff:
        errors.append(diff)
    for target in inputs.targets:
        compare(work, target, sides[0][target], sides[1][target], errors)
    save(work / "result.json", dict(errors=errors, summaries=summaries))
    print(name, summaries[0]["files"], sum(summaries[0]["counts"].values()), len(errors), flush=True)
    return bool(errors)


def main(args):
    folder = ROOT / "target/v07/R/events" / args.run
    folder.mkdir(parents=True)
    config = json.loads(args.config.read_bytes())
    src, tools, env = setup(folder, config, args.base)
    files = {"main.lite": MINIMUM}
    singles = {}
    failed = check_case(folder, "minimum", ["main.lite", "--no-gc"], files, inventory(files, {"main": "main"}),
                        tools, env, singles)
    files = {"main.lite": UPDATE}
    failed |= check_case(folder, "with", ["main.lite", "--no-gc"], files, inventory(files, {"main": "main"}),
                         tools, env, singles)
    if args.runtime:
        check_runtime(folder, src, env, config)
    if args.corpus:
        # Run the original validator and authored assertions unmodified.
        sys.path.insert(0, str(ROOT / "tools"))
        from checker_conformance import compare_snapshots
        from protocol.suite import file_cases
        work = folder / "corpus"
        isolated = work / "isolated"
        isolated.mkdir(parents=True)
        report = compare_snapshots(list(file_cases()), dict(checker=tools[0], reference=tools[1]), work, isolated)
        save(work / "report.json", report)
        print("corpus", report["passed"], report["total"], flush=True)
        failed |= not report["ok"]
    if not args.small:
        names = ["lexer", "parser", "resolver", "checker", "native", "lite"]
        for case in project_cases(src / "lite.toml", "current", names):
            failed |= check_case(folder, case.name, case.args, case.files, case.inputs, tools, env, singles)
    save(folder / "result.json", {"passed": not failed, "small": args.small,
                                   "corpus": args.corpus, "runtime": args.runtime})
    return int(failed)


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("run")
    parser.add_argument("--config", type=Path, required=True)
    parser.add_argument("--base", type=Path, default=ROOT / "selfhost")
    parser.add_argument("--small", action="store_true")
    parser.add_argument("--runtime", action="store_true", help="build native and probe both failures and success")
    parser.add_argument("--corpus", action="store_true", help="include independent file_cases, repeat and reverse")
    sys.exit(main(parser.parse_args()))
