"""Windows x64 A14-A16 tests. Run in a configured x64 MSVC shell.

python -I tools/v06_abi.py --seed target/debug/lite.exe --native path/to/native.exe
--unit runs only the source-driven ABI, C/LLVM and seed-side tests.
"""
import argparse
import json
import os
import re
import shutil
import subprocess
import tempfile
from pathlib import Path
from string import Template

ROOT = Path(__file__).resolve().parents[1]
FIX = ROOT / "tests/v06/abi"
HAND = ROOT / "tests/checker/hand"
TOOLCHAIN = Path(os.environ.get("LITE_TOOLCHAIN", ROOT / "target/toolchain")).resolve()
WORK = ROOT / "target/v06/abi"


def require(ok, message):
    if not ok:
        raise AssertionError(message)


def run(label, args, code=0, data=b""):
    cmd = list(map(str, args))
    base = WORK / label
    base.with_suffix(".argv.json").write_text(json.dumps(cmd, indent=2), encoding="utf-8")
    result = subprocess.run(cmd, cwd=WORK, input=data, capture_output=True, timeout=240)
    base.with_suffix(".stdout").write_bytes(result.stdout)
    base.with_suffix(".stderr").write_bytes(result.stderr)
    base.with_suffix(".status").write_text(str(result.returncode), encoding="ascii")
    require(result.returncode == code, f"{label}: expected {code}, got {result.returncode}\n"
            f"{result.stderr[:600]!r} {result.stdout[:600]!r}")
    return result


def put(path, text):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(text, encoding="utf-8", newline="\n")


def project(path, name):
    put(path / "lite.toml", f'[project]\nname = "{name}"\nsource = "src"\n'
                            f'[targets]\n{name} = "cmd.{name}"\n')
    return ["--project", path / "lite.toml", "--target", name]


def compile_probe(seed):
    path = WORK / "probe"
    src = ROOT / "selfhost/src"
    # This probe can be built before other MIR passes are linked. Use the
    # project's analyzer, instance collector and input bindings unmodified.
    for directory in ("semantics", "syntax"):
        for source in (src / directory).rglob("*.lite"):
            if source.name.startswith("mir_") and not source.name.startswith("mir_abi"):
                if source.name not in ("mir_model.lite", "mir_control_state.lite", "mir_helpers.lite"):
                    continue
            dest = path / "src" / source.relative_to(src)
            dest.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(source, dest)
    shutil.copyfile(FIX / "probe.lite", path / "src/semantics/check/probe.lite")
    put(path / "src/cmd/probe/main.lite", (FIX / "entry.lite").read_text(encoding="utf-8"))
    built = run("build-probe", [seed, "build", *project(path, "probe"), "--no-gc", "--json"])
    return Path(json.loads(built.stdout)["output"])


def analyze(probe, label, *args):
    result = run("probe-" + label, [probe, *args])
    rows = [line.split("|") for line in result.stdout.decode().splitlines()]
    types = {r[1]: r[2:] for r in rows if r[0] == "type"}
    functions = [r[1:] for r in rows if r[0] == "fn"]
    rejected = {r[1] for r in rows if r[0] == "reject"}
    return types, functions, rejected


def signature(functions, name, result, params):
    entries = [row for row in functions if row[0] == name]
    require(len(entries) == 1 and entries[0][2:] == result + params,
            f"{name} expected {result + params}, got {entries}")
    return entries[0]


def plans(probe):
    types, platform, rejected = analyze(probe, "layout", FIX / "layout.lite")
    read_result = ["i32", "List<byte>", "fs.FsError"]
    read_params = ["out:-1:out:ptr:8:List<byte>", "error:-1:error:ptr:4:fs.FsError", "arg:0:read:ptr:8:path.Path"]
    signature(platform, "ReadBytes", read_result, read_params + ["arg:1:read:i32:4:int"])
    raw = signature(platform, "RawReadBytes", read_result, read_params + ["arg:1:read:ptr:4:int"])
    require(raw[1] == "lite_fs_read_bytes", "platform symbol mismatch")
    lexer, functions, _ = analyze(probe, "lexer", "--project", ROOT / "selfhost/lite.toml", "--target", "lexer")
    for name, row in lexer.items():
        require(name not in types or row == types[name], f"layout changed across projects: {name}")
        types[name] = row
    signature(functions, "Next", ["i32", "syntax.scanner.LexStep", "syntax.scanner.Diagnostic"],
              ["out:-1:out:ptr:4:syntax.scanner.LexStep", "error:-1:error:ptr:8:syntax.scanner.Diagnostic",
               "arg:0:read:ptr:8:string", "arg:1:mut:ptr:4:syntax.scanner.Cursor"])
    signature(functions, "RawWrite", ["i32", "void", "io.OutputError"],
              ["error:-1:error:ptr:4:io.OutputError", "arg:0:read:ptr:8:string"])
    _, calls, faults = analyze(probe, "calls", FIX / "calls.lite")
    require(rejected | faults == {"payload", "outputs", "environment", "address", "signature"},
            "missing ABI fault detection")
    outputs = ["out:-1:out:ptr:4:int", "error:-1:error:ptr:4:Fault"]
    result = ["i32", "int", "Fault"]
    signature(calls, "Read", result, outputs + ["arg:0:mut:ptr:4:Acc",
              "arg:1:move:ptr:8:ListBuilder<int>", "arg:2:read:i32:4:int"])
    params = outputs + ["env:-1:env:ptr:8:", "arg:0:read:i32:4:int"]
    signature(calls, "Step", result, params)
    callback = signature(calls, "borrow fn(int) -> int throws Fault", result, params)
    _, batch, _ = analyze(probe, "batch", ROOT / "examples/batch.lite")
    signature(batch, "Report", ["void", "void", ""], ["receiver:0:mut:ptr:4:Total", "arg:1:read:i32:4:int"])
    _, first, _ = analyze(probe, "first", FIX / "first.lite")
    entries = [f for f in first if f[0] == "First"]
    require(sorted(f[3] for f in entries) == ["List<int>", "int", "string"] and
            len({f[1] for f in entries}) == 3, f"wrong generic specialization {entries}")
    for name, code in (("instance_growth", "E1003"), ("fn_escape", "E1703")):
        p = run("reject-" + name, [probe, HAND / name / "main.lite"], 1)
        require(f"issue|{code}|" in p.stdout.decode(), name)
    # Size grows to 2^31 without a huge input or allocation.
    overflow = ["type D0 { int X; }"]
    for n in range(1, 30):
        overflow.append(f"type D{n} {{ D{n-1} A; D{n-1} B; }}")
    put(WORK / "overflow.lite", "\n".join(overflow + ["int Main() { return 0; }", ""]))
    p = run("reject-overflow", [probe, WORK / "overflow.lite"], 2)
    require(b"layout overflow" in p.stdout and b"D29" in p.stdout, "missing checked size overflow")
    return types, callback


def dimensions(name, row):
    size, align, stride, payload = map(int, row[:4])
    require(stride == max(size, 1), name + " stride")
    offsets = list(map(int, row[7:]))
    if payload >= 0:
        offsets = [payload]
    if name in ("StringView", "ListView<byte>"):
        offsets = [0, 8]
    return [size, align, *offsets]


def llvm_measures(types):
    # Ask LLVM's target DataLayout for allocation size (GEP to element 1),
    # alignment (offset after i8) and offsets in each emitted aggregate.
    values, expected = [], []
    for name, row in types.items():
        ll = row[6]
        if ll == "void":
            continue
        dims = dimensions(name, row)
        expected.extend((name, n) for n in dims)
        geps = [f"{ll}, ptr null, i32 1", f"{{i8, {ll}}}, ptr null, i32 0, i32 1"]
        for i in range(len(dims) - 2):
            if int(row[3]) >= 0:
                i = 2 if name.startswith(("io.", "fs.", "env.", "process.")) else 1
            geps.append(f"{ll}, ptr null, i32 0, i32 {i}")
        values.extend(f"i64 ptrtoint (ptr getelementptr ({gep}) to i64)" for gep in geps)
    prefix = 'target triple = "x86_64-pc-windows-msvc"\n'
    prefix += f"@measure_count = constant i64 {len(values)}\n"
    prefix += f"@measures = constant [{len(values)} x i64] [\n" + ",\n".join(values) + "\n]\n"
    return prefix, expected


def roundtrip(types, callback):
    for name, dims in {"Empty": [0, 1], "EmptyCase": [4, 4, 4], "InputError": [8, 4, 4],
                       "io.InputError": [24, 4, 8], "syntax.scanner.TokenKind": [8, 4, 4],
                       "syntax.scanner.LexStep": [20, 4, 4], "Shared<Node>?": [8, 8],
                       "Holder<Tight>": [12, 4, 0, 4], "Holder<string>": [16, 8, 0, 8]}.items():
        require(dimensions(name, types[name]) == dims, f"{name} expected {dims}, got {types[name]}")
    for name in ("Shared<Node>?", "Node"):
        require(types[name][4:6] == ["false", "true"], name + " trace")
    for name in ("Mix", "Holder<string>", "fs.FileWriter", "fs.TempDir", "fs.FileLock"):
        require(types[name][4:6] == ["true", "false"], name + " drop")
    run("compile-c", ["cl.exe", "/nologo", "/c", "/std:c11", "/W4", "/WX", "/MT", "/O2",
                      "/I" + str(ROOT / "runtime"), FIX / "roundtrip.c"])
    prefix, expected = llvm_measures(types)
    template = Template((FIX / "roundtrip.ll.in").read_text(encoding="utf-8"))
    args = [p.split(":") for p in callback[5:]]
    blob = b"ab\xffxy"
    (WORK / "input.bin").write_bytes(blob)
    for bad in (False, True):
        label = "bad-offset" if bad else "roundtrip"
        llvm = template.substitute(stride=types["Loose"][2], count=types["Loose"][8], flag=types["Loose"][9],
                                   payload=4 if bad else types["io.InputError"][3],
                                   end=types["io.ByteRange"][8], length=types["io.ByteRange"][9],
                                   ret=callback[2], arguments=", ".join(f"{p[3]} %{p[0]}" for p in args))
        put(WORK / f"{label}.ll", prefix + llvm)
        run(label + "-opt", [TOOLCHAIN / "bin/opt.exe", "-passes=verify,default<O2>,verify",
                             f"{label}.ll", "-o", f"{label}.bc"])
        run(label + "-llc", [TOOLCHAIN / "bin/llc.exe", "-filetype=obj", f"{label}.bc", "-o", f"{label}-ir.obj"])
        run(label + "-link", ["link.exe", "/nologo", "/machine:x64", "/subsystem:console", "/out:" + label + ".exe",
                              "roundtrip.obj", f"{label}-ir.obj", TOOLCHAIN / "lib/lite_rt.lib", "kernel32.lib"])
        result = run(label, [WORK / f"{label}.exe"], 31 if bad else 0, blob)
        lines = [s.split("|") for s in result.stdout.decode().splitlines()]
        measured = [int(n) for row in lines if row[0] == "LLVM" for n in row[1:]]
        require(len(measured) == len(expected), "incomplete LLVM output")
        for (name, n), actual in zip(expected, measured):
            require(n == actual, f"{name} ABI {n}, LLVM {actual}")
        c = {r[1]: list(map(int, r[2:])) for r in lines if r[0] == "C"}
        require(len(c) == 30, "incomplete C output")
        for name, values in c.items():
            require(dimensions(name, types[name]) == values, f"{name} ABI {types[name]}, C {values}")
        require((["roundtrip", "ok"] in lines) == (not bad), label)
    return {"llvm_measurements": len(expected), "c_types": len(c), "bad_offset_status": 31}


def cases():
    batch = (ROOT / "examples/batch.lite").read_text(encoding="utf-8")
    require(batch.count("x >= limit") == 1, "batch predicate moved")
    inputs = {name: (FIX / (name + ".lite")).read_text(encoding="utf-8")
              for name in ("first", "calls", "records")}
    inputs.update(batch=batch, strict=batch.replace("x >= limit", "x > limit"))
    for name in ("method_instances", "fn_each", "fn_failure", "fn_reborrow", "identity_depth"):
        inputs[name] = (HAND / name / "main.lite").read_text(encoding="utf-8")
    for name, text in inputs.items():
        source = WORK / name / "main.lite"
        put(source, text)
        output = b"invoke\nfail\ncaught\n" if name == "fn_failure" else b""
        runs = [([], 22 if name == "strict" else 42, output)]
        if name == "calls":
            runs.append((["failure"], 22, b""))
        yield name, [source], runs
    path = WORK / "scanner"
    put(path / "src/cmd/scan/main.lite", (FIX / "scanner.lite").read_text(encoding="utf-8"))
    shutil.copytree(ROOT / "selfhost/src/syntax/scanner", path / "src/syntax/scanner")
    yield "scanner", project(path, "scan"), [([], 42, b"")]


def check_first(plan, ir):
    first = [x for x in plan["instances"] if x["name"] == "First"]
    require(len(first) == 3, "expected 3 First instances")
    for name, retain, count in (("int", None, 2), ("string", "lite_retain", 1),
                                ("List<int>", "lite_list_retain", 1)):
        ids = [x["id"] for x in first if x["type_arguments"] == [name]]
        require(len(ids) == 1, f"missing First<{name}>")
        edges = [e for e in plan["edges"] if e["to"] == ids[0]]
        require(len(edges) == count, f"wrong First<{name}> edges")
        body = re.search(rf"^define [^\n]*@F\.{ids[0]}\(.*?^\}}", ir, re.M | re.S)
        require(body, f"missing First<{name}> body")
        found = set(re.findall(r"call void @(lite_(?:list_)?retain)\(", body.group()))
        require(found == ({retain} if retain else set()), f"First<{name}> retain {found}")


def check_dispatch(plan):
    reads = [x for x in plan["instances"] if x["name"] == "Read"]
    require(len(reads) == 2, "expected two Store<int>.Read instances")
    targets = set()
    for name, expected in (("Low", 2), ("High", 1)):
        rows = [x["id"] for x in reads if x["owner_arguments"] == ["int"] and x["type_arguments"] == [name]]
        require(len(rows) == 1, f"missing Store<int>.Read<{name}>")
        callers = [e for e in plan["edges"] if e["to"] == rows[0] and e["kind"] == "direct"]
        callees = [e["to"] for e in plan["edges"] if e["from"] == rows[0] and e["kind"] == "dispatch"]
        require(len(callers) == expected and len(callees) == 1, f"wrong dispatch edges for {name}")
        targets.add(callees[0])
    require(len(targets) == 2, "distinct static targets were merged")


def check_scanner(plan, ir):
    # Audit both call sites in the unoptimized module. Follow successor
    # labels, not physical block order. The inactive slot must not be
    # referenced at all, even via a GEP or a release helper.
    target, = [x["id"] for x in plan["instances"] if x["name"] == "Next"]
    main = re.search(r"^define [^\n]*@F\.0\(.*?^\}", ir, re.M | re.S).group()
    parts = re.split(r"^(\w+):\n", main, flags=re.M)
    blocks = dict(zip(parts[1::2], parts[2::2]))
    sites = 0
    for block in blocks.values():
        call = re.search(rf"call i32 @F\.{target}\(ptr (%\w+), ptr (%\w+), ptr (%\w+), ptr (%\w+)\)", block)
        if not call:
            continue
        sites += 1
        out, error, source, cursor = call.groups()
        require(len({out, error, source, cursor}) == 4, "scanner.Next aliased slots")
        tail = block[call.end():]
        successors = re.findall(r"label %(\w+)", tail)
        require(len(successors) == 2 and not re.search(rf"({out}|{error})\b", tail), "premature result access")
        for start, inactive in zip(successors, (error, out)):
            seen, todo = set(), [start]
            while todo:
                label = todo.pop()
                if label in seen:
                    continue
                seen.add(label)
                body = blocks[label]
                require(not re.search(rf"{inactive}\b", body), f"scanner.Next inactive {inactive} in {label}")
                todo.extend(re.findall(r"label %(\w+)", body))
    require(sites == 2, f"expected two scanner.Next calls, got {sites}")


def audit(name, report):
    files = report["artifacts"]
    plan = json.loads(Path(files["instances"]).read_bytes())
    ir = Path(files["ir"]).read_text(encoding="utf-8")
    if name == "first":
        check_first(plan, ir)
    if name == "method_instances":
        check_dispatch(plan)
    if name == "scanner":
        check_scanner(plan, ir)


def behavior(seed, native):
    compilers = [("seed", seed)]
    if native:
        compilers.append(("native", native))
        for name, code in (("instance_growth", "E1003"), ("fn_escape", "E1703")):
            source = WORK / name / "main.lite"
            put(source, (HAND / name / "main.lite").read_text(encoding="utf-8"))
            p = run("native-reject-" + name, [native, "build", source, "--emit", "mir", "--json", "--no-gc"], 1)
            report = json.loads(p.stdout)
            require(report["status"] == "source_error" and not report["output"] and
                    code in {d["code"] for d in report["diagnostics"]}, name + " rejection")
    totals = {}
    for name, files, runs in cases():
        for backend, compiler in compilers:
            label = f"{backend}-{name}"
            options = ["--no-cache"] if backend == "native" else []
            built = run(label + "-build", [compiler, "build", *files, "--no-gc", "--test-runtime", "--json", *options])
            report = json.loads(built.stdout)
            require(report["ok"], label)
            if backend == "native":
                require(report["backend"] == "selfhost", "unexpected backend")
                if name in ("first", "method_instances", "scanner"):
                    audit(name, report)
            for i, (args, status, output) in enumerate(runs):
                result = run(f"{label}-{i}", [report["output"], *args], status)
                require(result.stdout == output, f"{label} expected {output!r}, got {result.stdout!r}")
                require(re.fullmatch(rb"lite:alloc calls=\d+ live=0\r?\n", result.stderr),
                        f"{label} resource probe: {result.stderr!r}")
                totals[backend] = totals.get(backend, 0) + 1
    return totals


def main():
    global WORK
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--seed", "--lite", type=Path, required=True)
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--native", type=Path)
    mode.add_argument("--unit", action="store_true")
    opts = parser.parse_args()
    seed = opts.seed.resolve(strict=True)
    native = opts.native.resolve(strict=True) if opts.native else None
    WORK.mkdir(parents=True, exist_ok=True)
    WORK = Path(tempfile.mkdtemp(prefix="run-", dir=WORK))
    print(WORK, flush=True)
    probe = compile_probe(seed)
    types, callback = plans(probe)
    summary = roundtrip(types, callback)
    summary["behavior_runs"] = behavior(seed, native)
    summary["unit_only"] = opts.unit
    put(WORK / "summary.json", json.dumps(summary, indent=2) + "\n")
    print(json.dumps(summary))


if __name__ == "__main__":
    main()
