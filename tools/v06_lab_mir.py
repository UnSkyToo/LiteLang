"""A31 2–5. Build isolated faulty native compilers, prepare blind inputs and replay repairs.

Run initial once, then provide only <task>/<condition>/input.json to each participant.
Place their unaltered answer.json beside input.json. Run apply TASK CONDITION to
inspect the diff before judge TASK CONDITION compiles and runs the edited compiler.
Only run reviewed code. Each attempt gets its own directory with raw logs.

For another snapshot use initial --source selfhost --work target/v06/labmir/final
with --seed and --toolchain, then repeat these flags with judge TASK CONDITION
--answers target/v06/labmir. Use control with the same snapshot flags for an
independent run without participant edits. Never count controls as AI trials.
"""
import argparse
import difflib
import hashlib
import json
import os
from pathlib import Path
import runpy
import shutil
import subprocess
import tempfile
import time

ROOT = Path(__file__).resolve().parents[1]
CORE = ROOT / "target/v06/core"
LAB = ROOT / "target/v06/labmir"
CHECK = Path("src/semantics/check")
TEST = ROOT / "tests/v06"
HAND = ROOT / "tests/checker/hand"
ORACLE = runpy.run_path(str(TEST / "lab_mir/oracle.py"))
CASES = {
    2: TEST / "oracle/boundary.lite",
    3: HAND / "cleanup_1/main.lite",
    4: TEST / "abi/calls.lite",
    5: TEST / "oracle/nested.lite",
}
ENV = '    if (env) { params.Add(AbiParam("env", -1, Unknown(), "env", "ptr", 8)); }\n'
MUTATIONS = {
    2: ("mir_control.lite", 'MOp.Cancel(id), MNone(), [], at, "cancel"',
        'MOp.EndLoan(id), MNone(), [], at, "end_loan"'),
    3: ("mir_expr_call.lite", '            return MMove(pending);',
        '            b.Live.RemoveLast();\n            return MMove(pending);'),
    4: ("mir_abi.lite", ENV, ""),
    5: ("mir_flow.lite", "MFOwn(local) && s.Abi.Get(local.Type).Trace",
        "MFOwn(local) && local.Kind != MStorage.Temp && s.Abi.Get(local.Type).Trace"),
}


def require(condition, message):
    if not condition:
        raise ValueError(message)


def digest(data):
    return hashlib.sha256(data).hexdigest()


def encode(value):
    return (json.dumps(value, ensure_ascii=False, separators=(",", ":")) + "\n").encode()


def save(path, value):
    path.write_bytes(encode(value))


def read(path):
    return json.loads(path.read_bytes().decode())


def replace(src, old, new):
    require(old and src.count(old) == 1, f"non-unique anchor {old!r}")
    return src.replace(old, new)


def copy_tree(src, dest):
    dest.mkdir(parents=True)
    shutil.copyfile(src / "lite.toml", dest / "lite.toml")
    shutil.copytree(src / "src", dest / "src")


def identity(src):
    paths = [src / "lite.toml", *sorted((src / "src").rglob("*.lite"))]
    return {p.relative_to(src).as_posix(): digest(p.read_bytes()) for p in paths}


def patch(path, src, target):
    path.write_bytes("".join(difflib.unified_diff(
        src.splitlines(True), target.splitlines(True), "before", "after")).encode())


def invoke(d, cmd, timeout=300, probe=False):
    d.mkdir(parents=True)
    cmd = list(map(str, cmd))
    meta = dict(cmd=cmd, cwd=str(d), compiler=digest(Path(cmd[0]).read_bytes()),
                toolchain=str(TOOLCHAIN))
    env = dict(os.environ, LITE_TOOLCHAIN=str(TOOLCHAIN))
    for key in ("LITE_TEST_LIST", "LITE_TEST_COPIES"):
        env.pop(key, None)
        if probe:
            env[key] = "1"
    meta.update(probe=probe, timeout=timeout)
    save(d / "run.json", meta)
    start = time.monotonic()
    with (d / "stdout").open("wb") as out, (d / "stderr").open("wb") as err:
        result = subprocess.run(cmd, cwd=d, env=env,
                                stdout=out, stderr=err, stdin=subprocess.DEVNULL, timeout=timeout)
    meta.update(exit=result.returncode, seconds=round(time.monotonic() - start, 3))
    save(d / "run.json", meta)
    return result.returncode


def build_native(d):
    src = d / "project"
    save(d / "sources.json", identity(src))
    rc = invoke(d / "compile", [SEED, "build", "--project", src / "lite.toml",
                                "--target", "native", "--no-gc", "--json"])
    exe = src / ".lite/native/native.exe"
    require(rc == 0 and exe.is_file(), f"compiler build failed: {d}/compile")
    return exe


def faulty(n, original):
    _, old, new = MUTATIONS[n]
    fault = replace(original, old, new)
    if n == 4:
        anchor = "    if (throwsValue) {\n"
        fault = replace(fault, anchor, ENV + anchor)
    return fault


def mutate(n, d, src):
    project = d / "project"
    copy_tree(src, project)
    path = project / CHECK / MUTATIONS[n][0]
    original = path.read_bytes().decode()
    fault = faulty(n, original)
    patch(d / "fault.diff", original, fault)
    path.write_bytes(fault.encode())
    return build_native(d)


TASKS = {
    2: ("b.Add(Step(n)?);", "Step(n)?", "void MCUnwind(",
        "修复退出路径的借用状态。Step 失败不能调用 Add，成功仍必须写入。"
        "只读迭代和隐式可写接收者的预留要区分，保持逆序清理。"
        "可用 MOp.Reserve/Activate/Cancel/EndLoan(id)，角色用对应小写下划线名。"),
    3: ("return Take(move b, Step(mode)?, mode)?;", "Step(mode)?", "MArg MExprArgument(",
        "修复可失败实参的移交。说明 Step 失败、Take 成功及进入后抛错三条路径各由谁清理 b。"
        "MExprResult 将新所有者登记到 b.Live 尾部，退出时按 Live 逆序结束仍存活的值，"
        "调用入口消耗 move 实参。不可复制、泄漏或重复释放。"),
    4: ("return f(n)?;", "f(n)?", "FnAbi AbiFunction(",
        "修复可失败函数值的物理签名。隐藏参数按存在性依次为成功槽、错误槽、环境，之后是接收者和实参。"
        "保留无环境及 void 规则。只允许读取所选结果，捕获修改在成功和失败后都可见。"),
    5: ("shared Pair(shared Leaf(20), shared Leaf(22))", "shared Leaf(20)", "    if (s.Gc) {\n        var row = 0;",
        "修复 MFPrepare 根登记。每次分配前都可能收集，前一实参必须仍可达。"
        "MFOwn 判断自有槽，布局 Trace 标明需追踪，s.Roots 在入口注册、退出逆序撤销。"
        "保持无 GC 路径，禁止永久保活、全部槽无条件登记或跳过收集。"),
}
EXPECTED = {2: "invalid end of pending loan", 3: "missing cleanup for local",
            4: "error slot", 5: "missing root"}


def validate_rejection(d, n):
    r = read(d / "reject/stdout")
    run = read(d / "reject/run.json")
    require(run["compiler"] == digest((d / "project/.lite/native/native.exe").read_bytes())
            and run["exit"] == 2 and r["status"] == "internal_error" and r["backend"] == "selfhost"
            and r["stage"] == "generate" and EXPECTED[n] in r["message"]
            and r["publication"] == "not_published" and not r["artifacts"] and not r["output"]
            and not Path(r["manifest"]).exists() and not (d / "main.exe").exists(),
            f"unexpected initial rejection {d}: {r['message']}")
    return r["diagnostics"]


def prepare(base, n, reference):
    root = base / str(n)
    d = root / "initial"
    diagnostics = validate_rejection(d, n)
    trigger, focus, anchor, constraints = TASKS[n]
    name = MUTATIONS[n][0]
    src = (d / "project" / CHECK / name).read_bytes().decode()
    start = src.index(anchor)
    end = src.index("\n}" if n != 5 else "\n    }", start) + (2 if n != 5 else 6)
    editable = src[start:end]
    main = d / "main.lite"
    require(trigger.encode() in main.read_bytes(), trigger)
    offset = main.read_bytes().index(focus.encode())
    q = d / "query"
    if not q.exists():
        invoke(q, [reference, "mir", main, "--offset", offset, "--why", "--json",
                   "--max-bytes", 4096] + (["--no-gc"] if n != 5 else []))
    page = read(q / "stdout")
    require(read(q / "run.json")["compiler"] == digest(reference.read_bytes())
            and read(q / "run.json")["exit"] == 0 and page["ok"] and page["result"]
            and page["offset"] == offset and len((q / "stdout").read_bytes()) <= 4096
            and page["inputs"][0]["fingerprint"] == digest(main.read_bytes()), "invalid local query")
    common = dict(task="修复 LiteLang 0.6.0 编译器中下列函数的局部错误，保持验证和语言行为。",
                  constraints=constraints, trigger=trigger, diagnostics=diagnostics, file=name,
                  editable=editable,
                  response="只提交单个 answer.json 对象，四项均为字符串。diagnosis 写原因，before 写 editable 内唯一连续原文，"
                           "after 写一次替换的代码（可为空），proof 解释约束与各路径。不得修改其他位置、绕过验证或特判样例。")
    metadata = dict(start=len(src[:start].encode()), end=len(src[:end].encode()),
                    main=digest(main.read_bytes()), fault=digest(src.encode()),
                    reference=read(q / "run.json")["compiler"], query_bytes=len((q / "stdout").read_bytes()))
    for condition in ("plain", "why"):
        payload = common.copy()
        if condition == "why":
            payload["同一用例在正常新端的只读局部依据"] = page
        data = encode(payload)
        target = root / condition / "input.json"
        target.parent.mkdir(exist_ok=True)
        if target.exists():
            require(target.read_bytes() == data, "refusing to replace visible input")
        else:
            target.write_bytes(data)
        metadata[condition] = dict(bytes=len(data), sha256=digest(data))
    save(d / "inputs.json", metadata)
    print(n, metadata, flush=True)


def libraries():
    # Direct native.exe consumes LIB. Prefer an explicitly selected SDK.
    if os.environ.get("LIB") or os.name != "nt":
        return
    base = Path(os.environ["ProgramFiles(x86)"])
    sdk = max((base / "Windows Kits/10/Lib").glob("*/um/x64/kernel32.[Ll]ib")).parents[2]
    pattern = "Microsoft Visual Studio/*/*/VC/Tools/MSVC/*/lib/x64/libcmt.lib"
    vc = max(p for root in (base, Path(os.environ["ProgramFiles"])) for p in root.glob(pattern))
    os.environ["LIB"] = os.pathsep.join(map(str, [vc.parent, sdk / "um/x64", sdk / "ucrt/x64"]))


def build_test(d, compiler, source, gc=False, extra=(), bad=None):
    d.mkdir(parents=True)
    path = d / "main.lite"
    path.write_bytes(source)
    cmd = [compiler, "build", path, "--no-cache", "--json", "--json-version", 2, "--linker", "lld", *extra]
    if not gc:
        cmd.append("--no-gc")
    rc = invoke(d / "build", cmd)
    report = read(d / "build/stdout")
    backend = "seed" if compiler == SEED else "selfhost"
    require(report["backend"] == backend, "wrong backend")
    if bad:
        code, span = bad
        require(rc == 1 and not report["ok"] and report["status"] == "source_error"
                and report["publication"] == "not_published" and not report.get("output")
                and not report.get("artifacts") and not list(d.rglob("*.exe"))
                and not list(d.rglob("*.ll")) and not list(d.rglob("*.obj")), f"bad input generated: {d}")
        diag, = report["diagnostics"]
        require(diag["code"] == code and diag["primary"] == dict(file="main.lite", start=span[0], end=span[1]),
                f"wrong source rejection: {diag}")
        return
    require(rc == 0 and report["ok"], f"build failed: {d}/build/stdout")
    output = Path(report["output"])
    if str(output).startswith("\\\\?\\"):
        output = Path(str(output)[4:])
    require(output.resolve().is_relative_to(d.resolve()) and output.is_file(), "output outside fresh trial")
    if backend == "selfhost":
        key = "mir" if "--emit" in extra else "exe"
        require(report["sha256"][key] == digest(output.read_bytes()), "artifact digest mismatch")
    return output


def suite(n, native, d, src):
    libraries()
    results = []
    save(d / "environment.json", dict(lib=os.environ.get("LIB"), source=digest(src),
                                    seed=digest(SEED.read_bytes()), native=digest(native.read_bytes())))
    invalid, code, span = ORACLE["invalid"](n, src)
    for backend, compiler in (("selfhost", native), ("seed", SEED)):
        build_test(d / backend / "negative", compiler, invalid, bad=(code, span))
        for index, (name, source, runs, drops, gc) in enumerate(ORACLE["cases"](n, src)):
            folder = d / backend / name
            if backend == "selfhost" and (index == 0 or n == 4):
                graph = build_test(folder / "graph", compiler, source, bool(gc), ("--emit", "mir"))
                ORACLE["VERIFY"][n](read(graph))
            for probe in (False, True):
                mode = folder / ("probe" if probe else "normal")
                exe = build_test(mode, compiler, source, bool(gc), ("--test-runtime",) if probe else ())
                for i, (status, stdout, count) in enumerate(runs):
                    log = mode / f"run-{i}"
                    rc = invoke(log, [exe, *(["x"] * count)], 15, probe)
                    save(log / "expected.json", dict(exit=status, stdout=stdout, probe=probe,
                                                     releases=drops if probe else None, gc=gc if probe else []))
                    raw = (log / "stderr").read_bytes()
                    actual, expected = (log / "stdout").read_bytes(), stdout.encode()
                    if actual != expected:
                        offset = next((i for i, (a, b) in enumerate(zip(actual, expected)) if a != b),
                                      min(len(actual), len(expected)))
                        raise ValueError(f"stdout byte {offset}: {actual[offset:offset + 24]!r} "
                                         f"expected {expected[offset:offset + 24]!r} at {log}")
                    require(rc == status, f"exit {rc} expected {status} at {log}")
                    if probe:
                        ORACLE["probe"](raw, drops, gc)
                    else:
                        require(not raw, f"unexpected stderr at {log}")
                    results.append(dict(log=log.relative_to(d).as_posix(), exit=rc))
    save(d / "behavior.json", dict(status="passed", runs=results, rejection=code, primary=span))
    print(n, len(results), "runs passed", d, flush=True)


def reference_for(source, base):
    if source == CORE / "m2":
        exe = CORE / "native-d2.exe"
        require(digest(exe.read_bytes()) == digest((source / ".lite/native/native.exe").read_bytes()),
                "m2 executable identity changed")
        return exe
    d = base / "reference"
    if not d.exists():
        copy_tree(source, d / "project")
        exe = build_native(d)
        save(d / "reference.json", dict(exe=digest(exe.read_bytes()), seed=digest(SEED.read_bytes())))
    exe = d / "project/.lite/native/native.exe"
    require(read(d / "reference.json") == dict(exe=digest(exe.read_bytes()), seed=digest(SEED.read_bytes()))
            and read(d / "sources.json") == identity(source), "choose a fresh --work for changed candidate")
    return exe


def verify_source(d, source, n):
    name = CHECK / MUTATIONS[n][0]
    pristine = identity(source)
    altered = dict(pristine)
    altered[name.as_posix()] = digest(faulty(n, (source / name).read_bytes().decode()).encode())
    require(altered == read(d / "sources.json") == identity(d / "project")
            and digest(SEED.read_bytes()) == read(d / "compile/run.json")["compiler"]
            and (d / "main.lite").read_bytes() == CASES[n].read_bytes(), "initial snapshot changed")
    return pristine


def initial(base, source, n, reference):
    d = base / str(n) / "initial"
    if not d.exists():
        exe = mutate(n, d, source)
        shutil.copyfile(CASES[n], d / "main.lite")
        invoke(d / "reject", [exe, "build", d / "main.lite", "--no-cache", "--json", "--json-version", 2]
               + (["--no-gc"] if n != 5 else []))
    pristine = verify_source(d, source, n)
    if source != CORE / "m2":
        require(pristine == read(base / "reference/sources.json"), "source changed since reference build")
    save(d / "pristine.json", pristine)
    prepare(base, n, reference)


def unique_fields(fields):
    obj = dict(fields)
    require(len(fields) == len(obj), "duplicate answer field")
    return obj


def change(editable, raw):
    answer = json.loads(raw.decode(), object_pairs_hook=unique_fields)
    require(isinstance(answer, dict) and set(answer) == {"diagnosis", "before", "after", "proof"}
            and all(isinstance(v, str) for v in answer.values()) and answer["diagnosis"].strip()
            and answer["proof"].strip() and answer["before"] != answer["after"], "invalid answer")
    return replace(editable, answer["before"], answer["after"])


def apply(base, answers, n, arm, d):
    root = base / str(n)
    fault = root / "initial"
    meta = read(fault / "inputs.json")
    validate_rejection(fault, n)
    require(digest((fault / "main.lite").read_bytes()) == meta["main"], "changed fault source")
    trial = answers / str(n) / arm
    raw = (trial / "answer.json").read_bytes()
    (d / "answer.json").write_bytes(raw)
    visible = (trial / "input.json").read_bytes()
    (d / "input.json").write_bytes(visible)
    prev = read(trial.parent / "initial/inputs.json")
    require(digest(visible) == prev[arm]["sha256"] and prev["main"] == meta["main"], "changed visible input")
    editable = json.loads(visible.decode())["editable"]
    name = MUTATIONS[n][0]
    original = (fault / "project" / CHECK / name).read_bytes()
    start, end = meta["start"], meta["end"]
    require(digest(original) == meta["fault"] and original[start:end] == editable.encode(),
            "candidate has changed at the edit site; blind replay blocked")
    new = original[:start] + change(editable, raw).encode() + original[end:]
    copy_tree(fault / "project", d / "project")
    (d / "project" / CHECK / name).write_bytes(new)
    patch(d / "repair.diff", original.decode(), new.decode())
    save(d / "sources.json", identity(d / "project"))
    save(d / "edit.json", dict(task=n, arm=arm, input_sha256=digest(visible), answer_sha256=digest(raw),
                               input_bytes=len(visible), answer_bytes=len(raw), file=name,
                               before=meta["fault"], after=digest(new), original_start=prev["start"],
                               candidate_start=start, evidence="diagnosis and proof require separate review"))


def attempt(base, answers, source, n, arm, judge):
    d = Path(tempfile.mkdtemp(dir=base / str(n) / arm, prefix="judge-" if judge else "apply-"))
    print("evidence", d, flush=True)
    try:
        fault = base / str(n) / "initial"
        pristine = verify_source(fault, source, n)
        apply(base, answers, n, arm, d)
        if judge:
            same = pristine == read(d / "sources.json")
            if same:
                native = reference_for(source, base)
                require(read(fault / "inputs.json")["reference"] == digest(native.read_bytes())
                        and read(fault / "compile/run.json")["compiler"] == digest(SEED.read_bytes()),
                        "mismatched reference compiler")
            else:
                native = build_native(d)
            save(d / "compiler.json", dict(exe=str(native), sha256=digest(native.read_bytes()), reused=same))
            suite(n, native, d, (fault / "main.lite").read_bytes())
        save(d / "result.json", dict(status="behavior_passed" if judge else "applied",
                                     review="diagnosis, proof and patch require human assessment"))
    except Exception as exc:
        save(d / "result.json", dict(status="not_passed", reason=str(exc)))
        raise


def main():
    global SEED, TOOLCHAIN
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("action", choices=["initial", "control", "apply", "judge"])
    parser.add_argument("task", nargs="?", type=int, choices=CASES)
    parser.add_argument("condition", nargs="?", choices=["plain", "why"])
    parser.add_argument("--work", type=Path, default=LAB)
    parser.add_argument("--answers", type=Path, help="original laboratory root for final replay")
    parser.add_argument("--source", type=Path, default=CORE / "m2")
    parser.add_argument("--seed", type=Path, default=CORE / "lite-d1.exe")
    parser.add_argument("--toolchain", type=Path, default=CORE / "toolchain")
    args = parser.parse_args()
    SEED, TOOLCHAIN = args.seed.resolve(), args.toolchain.resolve()
    source, base = args.source.resolve(), args.work.resolve()
    require(base.is_relative_to(LAB.resolve()), "use a directory under target/v06/labmir")
    base.mkdir(parents=True, exist_ok=True)
    if args.action in ("apply", "judge"):
        if not args.task or not args.condition:
            parser.error("apply/judge requires task and condition")
        attempt(base, (args.answers or base).resolve(), source, args.task, args.condition, args.action == "judge")
    else:
        if args.condition or args.answers:
            parser.error("initial/control does not access participant answers")
        reference = reference_for(source, base)
        for n in [args.task] if args.task else CASES:
            if args.action == "initial":
                initial(base, source, n, reference)
            else:
                d = Path(tempfile.mkdtemp(dir=base, prefix=f"control-{n}-"))
                suite(n, reference, d, CASES[n].read_bytes())


if __name__ == "__main__":
    main()
