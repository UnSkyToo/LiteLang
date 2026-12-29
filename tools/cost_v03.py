"""Windows x64 v0.3 cost checks. Run in an x64 MSVC developer shell.

python -I tools/cost_v03.py --lite path/to/lite.exe --out report.json
"""
import argparse
from collections import Counter, defaultdict
import hashlib
import json
import os
from pathlib import Path
import platform
import re
import shutil
from statistics import median
import struct
import subprocess
import tempfile
import time


FIXTURES = Path(__file__).resolve().parents[1] / "tests/cost"
PHASES = ("to_list", "from_move", "view", "pass", "foreach", "save_one", "empty")
METRICS = ("alloc_calls", "text_copied_bytes", "copied_elements", "retains", "releases")
ROUNDS = 1024
SIZE = 64
BUILDS = 5
RUNS = 21


def require(condition, message):
    if not condition:
        raise ValueError(message)


def run(folder, *args, code=0):
    start = time.perf_counter_ns()
    p = subprocess.run(args, cwd=folder, input=b"", capture_output=True, timeout=120)
    ms = (time.perf_counter_ns() - start) / 1e6
    if p.returncode != code:
        output = (p.stdout + p.stderr).decode("utf-8", "replace")
        raise RuntimeError(f"{args} exited {p.returncode}, expected {code}\n{output}")
    return p, ms


def series(samples):
    return {"median_ms": median(samples), "samples_ms": samples}


def sizes(exe):
    """PE32+ virtual size excludes the on-disk file alignment padding."""
    image = exe.read_bytes()
    pe, = struct.unpack_from("<I", image, 0x3C)
    signature, machine, count, optional = struct.unpack_from("<4sHH12xH", image, pe)
    require((signature, machine) == (b"PE\0\0", 0x8664), f"invalid x64 image {exe}")
    for i in range(count):
        pos = pe + 24 + optional + 40 * i
        name, virtual, raw = struct.unpack_from("<8sI4xI", image, pos)
        if name.rstrip(b"\0") == b".text":
            require(virtual and raw, f"empty .text in {exe}")
            return {"exe_bytes": len(image), "text_bytes": virtual, "text_raw_bytes": raw}
    raise ValueError(f"missing .text in {exe}")


def definitions(ir, instances, folder):
    functions = {}
    for symbol, body in re.findall(r"^define [^\n]*?@F\.([^(]+)\([^\n]*\{\n(.*?)^\}",
                                   ir, re.M | re.S):
        require(symbol not in functions, f"duplicate IR definition {symbol}")
        functions[symbol] = body
    symbols = [item["symbol"] for item in instances]
    require(functions and Counter(symbols) == Counter(functions.keys()),
            f"instances differ from IR: {symbols} vs {list(functions)}")
    for item in instances:
        site = item["site"]
        path = folder / site["file"]
        require(path.parent == folder and 0 <= site["start"] < site["end"] <= path.stat().st_size,
                f"bad instance origin: {item}")
    return functions


def reuse(name, functions, instances):
    """Check edges too. Distinct definitions alone don't prove the calls use them."""
    generic = name == "generic"
    mode = "Generic" if generic else "Manual"
    choose = "Choose" if generic else "ChooseNumber"
    number = ("base.Identity", "int") if generic else ("base.Number",)
    rows = ("base.Identity", "List<List<int>>") if generic else ("base.Rows",)
    expected = {("Main",): [], number: [], rows: []}
    for module in ("left", "right"):
        entry = (f"{module}.{mode}",)
        local = (f"{module}.{choose}",) + (("int",) if generic else ())
        expected[("Main",)].append(entry)
        expected[entry] = [number, rows, local]
        expected[local] = []

    symbols = {(i["declaration"], *i["type_arguments"]): i["symbol"] for i in instances}
    require(len(symbols) == len(instances) and symbols.keys() == expected.keys(),
            f"{name} unexpected specialization set: {instances}")
    callers = defaultdict(list)
    for key, targets in expected.items():
        calls = re.findall(r"\bcall [^\n@]*@F\.([^(]+)\(", functions[symbols[key]])
        require(Counter(calls) == Counter(symbols[t] for t in targets),
                f"{name} wrong calls from {key}: {calls}")
        for target in calls:
            callers[target].append(key[0])
    shared = {s: sorted(names) for s, names in callers.items() if len(names) > 1}
    return {
        "generic_instances": sum(bool(i["type_arguments"]) for i in instances),
        "shared_callers": shared,
        "cross_module_reuses": sum(len(names) - 1 for names in shared.values()),
    }


def intervals(functions):
    """Collect calls between the same boundaries used by probe.c, including helpers."""
    blocks = functions["Measure"].split("@lite_list_count(")
    require(len(blocks) == 1 + 2 * len(PHASES), "unexpected Count boundary count")
    result = {}
    for phase, block in zip(PHASES, blocks[1::2], strict=True):
        bodies = [block]
        calls = set()
        for body in bodies:
            for callee in re.findall(r"\bcall [^\n@]*@([^(]+)\(", body):
                if callee.startswith("F.") and callee not in calls:
                    bodies.append(functions[callee[2:]])
                calls.add(callee)
        allowed = {"lite_list_view", "lite_list_range", "lite_list_at", "lite_panic",
                   "llvm.sadd.with.overflow.i32", "F.Length", "F.Sum", "F.Read", "F.Save"}
        if phase == "to_list":
            allowed.add("lite_list_copy")
        if phase == "save_one":
            allowed.add("lite_list_retain")
        require(calls <= allowed, f"{phase} unexpected IR calls: {calls - allowed}")
        result[phase] = sorted(calls)
    required = {"view": "lite_list_range", "pass": "F.Length", "foreach": "F.Read",
                "save_one": "lite_list_retain", "to_list": "lite_list_copy"}
    for phase, callee in required.items():
        require(callee in result[phase], f"{phase} missing {callee} in IR")
    return result


def inspect(folder, name, status, probe):
    build = folder / ".lite" / name
    ir = (build / "program.ll").read_text(encoding="utf-8")
    mapping = (build / "program.map").read_bytes().lower()
    require("@lite_gc_" not in ir and "@lite_io_" not in ir and
            b"lite_gc_" not in mapping and b"lite_io_" not in mapping and
            ("@lite_report(" in ir) == probe, f"{name} unexpected runtime dependencies")
    objects = sorted(p.name for p in build.glob("*.obj"))
    require(objects == ["core.obj", "list.obj", "program.obj"], objects)
    instances = status["instances"]
    require(instances == json.loads((build / "instances.json").read_bytes()), "manifest mismatch")
    functions = definitions(ir, instances, folder)
    result = {"instances": instances, "reachable_instances": len(instances), "objects": objects,
              "ir_sha256": hashlib.sha256(ir.encode()).hexdigest()}
    if name == "lists":
        result["interval_calls"] = intervals(functions)
        # Only the outer array of handles is copied. The inner int arrays stay shared.
        strides = re.findall(r"call ptr @lite_list_copy\(ptr [^,]+, i64 (\d+),", functions["Measure"])
        require(strides == ["8"], f"unexpected snapshot element layout: {strides}")
        result["element_stride_bytes"] = int(strides[0])
    else:
        result.update(reuse(name, functions, instances))
    return result


def totals(stderr):
    match = re.fullmatch(rb"lite:copy bytes=(\d+)\r?\n"
                         rb"lite:list copies=(\d+) retains=(\d+) releases=(\d+)\r?\n"
                         rb"lite:alloc calls=(\d+) live=0\r?\n", stderr)
    require(match, f"missing probes or nonzero live count: {stderr!r}")
    text, copies, retains, releases, alloc = map(int, match.groups())
    return dict(zip(METRICS, (alloc, text, copies, retains, releases)), live=0)


def relink(build, probe):
    # Compile a separate object, keeping both the original executable and list.obj intact.
    shutil.copyfile(FIXTURES / "probe.c", build / "probe.c")
    for name in ("list.c", "lite.h"):
        shutil.copyfile(FIXTURES.parents[1] / "runtime" / name, build / name)
    flags = ["/DLITE_TEST"] if probe else []
    run(build, "cl.exe", "/nologo", "/std:c11", "/utf-8", "/O2", "/Gy", "/MT", "/W4",
        "/WX", "/c", *flags, "probe.c")
    run(build, "link.exe", "/nologo", "/machine:x64", "/subsystem:console", "/opt:ref",
        "/opt:icf", "/out:intervals.exe", "program.obj", "core.obj", "probe.obj")
    return build / "intervals.exe"


def read_intervals(exe, expected_stderr):
    p, _ = run(exe.parent, exe)
    require(p.stderr == expected_stderr, f"relink changed runtime counters: {p.stderr!r}")
    data = json.loads(p.stdout)
    require(data["rounds"] == ROUNDS and data["hz"] > 0 and len(data["ticks"]) == len(PHASES)
            and all(t >= 0 for t in data["ticks"]), data)
    return data


def list_costs(build, stderr, stride):
    data = read_intervals(relink(build, True), stderr)
    results = {}
    for phase, values in zip(PHASES, data["counters"], strict=True):
        expected = [0] * len(METRICS)
        if phase == "to_list":
            expected = [2, 0, SIZE, SIZE, 0]
        if phase == "save_one":
            expected = [0, 0, 0, 1, 0]
        require(values == [v * ROUNDS for v in expected], f"{phase} unexpected totals: {values}")
        results[phase] = dict(zip(METRICS, (v // ROUNDS for v in values)))
        results[phase]["snapshot_bytes"] = results[phase]["copied_elements"] * stride
    return results


def list_times(build):
    exe = relink(build, False)
    hz = read_intervals(exe, b"")["hz"]
    samples = []
    for _ in range(RUNS):
        measured = read_intervals(exe, b"")
        require(measured["hz"] == hz, "QPC frequency changed")
        samples.append(measured["ticks"])
    result = {}
    for phase, ticks in zip(PHASES, zip(*samples), strict=True):
        result[phase] = {"samples_ticks": ticks, "median_ns_per_op": median(ticks) * 1e9 / hz / ROUNDS}
    return {"clock_hz": hz, "operations_per_sample": ROUNDS, "intervals": result,
            "includes_marker_overhead": True}


def measure(lite, root, name, exit_code):
    command = [lite, "build", name + ".lite", "--json", "--no-gc"]

    def build(trial, probe=False):
        # A fresh destination prevents stale artifacts and Windows sharing
        # violations when replacing an executable that has just run.
        folder = root / f"{name}-{trial}"
        folder.mkdir()
        for path in FIXTURES.glob("*.lite"):
            shutil.copyfile(path, folder / path.name)
        p, ms = run(folder, *command, *(["--test-runtime"] if probe else []))
        status = json.loads(p.stdout)
        exe = folder / (name + ".exe")
        require(status["ok"] and not status["requires_gc"] and status["io"] == [] and
                (folder / status["output"]) == exe and exe.is_file(), status)
        return exe, status, ms

    def launch(exe, probe=False):
        p, ms = run(exe.parent, exe, code=exit_code)
        require(not p.stdout and (probe or not p.stderr), f"{name}: {p.stdout!r} {p.stderr!r}")
        return p.stderr, ms

    # All validation is outside the process timers. Probe and timed builds use
    # independent runtime modes, so the counters cannot affect timed samples.
    exe, status, _ = build("probe", True)
    probe_ir = inspect(exe.parent, name, status, True)
    stderr, _ = launch(exe, True)
    result = {"exit": exit_code, "command": list(map(str, command)), "process_probe": totals(stderr)}
    if name == "lists":
        result["per_operation"] = list_costs(exe.parent / ".lite" / name, stderr,
                                             probe_ir["element_stride_bytes"])
        result["input"] = {"element": "List<int>", "count": SIZE, "reserve": 128,
                           "view_start": 1, "view_end_exclusive": 63}
        result["identity_checks"] = {"snapshot_distinct": True, "clear_refill_same": True,
                                     "move_same": True, "rounds": ROUNDS}
    build("warmup")
    builds = []
    for trial in range(BUILDS):
        exe, status, ms = build(trial)
        builds.append(ms)
    native_ir = inspect(exe.parent, name, status, False)
    require(native_ir["instances"] == probe_ir["instances"], f"{name} probe changed instances")
    result.update(native_ir)
    result.update(sizes(exe))
    launch(exe)
    result.update(build=series(builds), run=series([launch(exe)[1] for _ in range(RUNS)]))
    if name == "lists":
        result["timing"] = list_times(exe.parent / ".lite" / name)
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for flag in ("--lite", "--out"):
        parser.add_argument(flag, required=True, type=lambda p: Path(p).resolve())
    args = parser.parse_args()
    args.out.parent.mkdir(parents=True, exist_ok=True)
    os.environ["LITE_TEST_LIST"] = "1"
    os.environ["LITE_TEST_COPIES"] = "1"
    with tempfile.TemporaryDirectory(dir=args.out.parent, prefix="v03-cost-") as work:
        folder = Path(work)
        version = run(folder, args.lite, "--version")[0].stdout.decode().strip()
        require(version == "lite 0.4.0", f"expected lite 0.4.0, got {version}")
        report = {"compiler": version, "compiler_sha256": hashlib.sha256(args.lite.read_bytes()).hexdigest(),
                  "python": platform.python_version(),
                  "platform": platform.platform(), "warmups": 1, "builds": BUILDS, "runs": RUNS}
        for name, code in (("hand", 42), ("generic", 42), ("lists", 0)):
            report[name] = measure(args.lite, folder, name, code)
        require(report["hand"]["process_probe"] == report["generic"]["process_probe"],
                "handwritten and generic runtime costs differ")
    args.out.write_text(json.dumps(report, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")


if __name__ == "__main__":
    main()
