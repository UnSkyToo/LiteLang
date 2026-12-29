"""Windows x64 cost checks. Python 3.11+, MSVC x64 and the normal Lite LLVM setup.

python -I tools/resolver_bench.py --lite target/release/lite.exe --project selfhost/lite.toml --out target/resolver-cost.json
"""
import argparse
from collections import Counter
import ctypes
import hashlib
import io
import json
import os
from pathlib import Path
import platform
import re
import runpy
import shutil
from statistics import median
import subprocess
import tempfile
import time
import tomllib
import zipfile


TOOLS = Path(__file__).resolve().parent
TESTS = TOOLS.parent / "tests"
FIXTURES = TESTS / "v04_perf"
BUILDS, RUNS = 5, 21
STRATEGIES = ("strings", "file", "project")
PHASES = ("tree", "build", "lookup")
# Reuse the existing PE reader, PROCESS_MEMORY_COUNTERS layout and dumpbin lookup.
sizes = runpy.run_path(str(TOOLS / "cost_v03.py"))["sizes"]
parser_tools = runpy.run_path(str(TOOLS / "parse_bench.py"))
Counters = parser_tools["Counters"]
dependencies = parser_tools["dependencies"]


def require(condition, message):
    if not condition:
        raise ValueError(message)


def sha(data):
    return hashlib.sha256(data).hexdigest()


def describe(data):
    return dict(bytes=len(data), sha256=sha(data))


def materialize(folder, sources):
    for name, data in sources.items():
        path = folder / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(data)


def manifest(targets):
    lines = ['[project]', 'name = "compiler"', 'source = "src"', '', '[targets]']
    lines.extend(f'{key} = "{value}"' for key, value in targets.items())
    return ("\n".join(lines) + "\n").encode()


def inputs(project):
    old = {}
    for name in ("ast", "encode", "lexer", "parse", "parser", "scanner"):
        file = name + ".lite"
        old[f"src/{name}/{file}"] = (TESTS / "fixtures/v03/selfhost" / file).read_bytes()
    require(sha(b"".join(old.values())) == "b474b8d49887e151d2b9ce982ff65298cf2ffb13b74d183109c65a70196a8748",
            "v0.3 selfhost differs from b9da20f")
    old["lite.toml"] = manifest({"lexer": "lexer", "parser": "parser"})
    data = project.read_bytes()
    spec = tomllib.loads(data.decode("utf-8-sig"))
    require(spec["project"]["source"] == "src" and spec["targets"] ==
            {t: "cmd." + t for t in ("lexer", "parser", "resolver")}, "expected three selfhost targets")
    current = {p.relative_to(project.parent).as_posix(): p.read_bytes()
               for p in sorted((project.parent / "src").rglob("*.lite")) if p.is_file()}
    current["lite.toml"] = data
    # 6091 unique function names in six files. As in the historical corpus,
    # only Name nodes count (the primitive return type is a Type node).
    unique = {f"src/u{i}/names.lite": "".join(
        f"int N{j:05}() {{ return 0; }}\n" for j in range(i, 6091, 6)).encode() for i in range(6)}
    return {"v03": old, "selfhost": current, "unique": unique}


def run(folder, args):
    start = time.perf_counter_ns()
    p = subprocess.run(args, cwd=folder, capture_output=True, input=b"", timeout=300)
    ms = (time.perf_counter_ns() - start) / 1e6
    if p.returncode:
        raise RuntimeError(f"{args} exited {p.returncode}\n{(p.stdout+p.stderr).decode('utf-8', 'replace')}")
    return p.stdout, ms


def distribution(values):
    return dict(samples=values, median=median(values), maximum=max(values))


def inspect(exe, probe):
    folder = exe.parent
    ir = (folder / "program.ll").read_bytes()
    mapping = (folder / "program.map").read_bytes().lower()
    objects = sorted(p.name for p in folder.glob("*.obj"))
    expected = ["args.obj", "core.obj", "fs.obj", "io.obj", "list.obj", "program.obj", "table.obj"]
    require(objects == expected and all(name.encode() in mapping for name in objects),
            f"unexpected generated or linked objects: {objects}")
    require(b"lite_gc_" not in mapping and b"@lite_gc_" not in ir and
            (b"@lite_report(" in ir) == probe, "unexpected runtime mode")
    instances = json.loads((folder / "instances.json").read_bytes())
    definitions = re.findall(rb"^define [^\n]*?@F\.([^(]+)\(", ir, re.M)
    # Trusted standard Raw functions lower directly to C calls. They appear
    # in instances.json but have no @F. definition of their own.
    bindings = [i["symbol"] for i in instances if i["site"]["file"].startswith("std.")
                and re.fullmatch(r"std\$[a-z]+\$Raw\w+", i["symbol"])]
    symbols = [i["symbol"].encode() for i in instances if i["symbol"] not in bindings]
    require(symbols and Counter(symbols) == Counter(definitions)
            and not any(i["requires_gc"] for i in instances), "instance manifest differs from no-GC IR")
    return dict(objects=objects, instances=instances, reachable_instances=len(instances),
                native_bindings=bindings, generated_functions=len(definitions),
                generic_instances=sum(bool(i["type_arguments"]) for i in instances),
                ir_sha256=sha(ir), **sizes(exe))


def build(lite, work, source, name):
    command = [lite, "build", "--project", "lite.toml", "--target", name, "--no-gc"]

    def compile_one(label, probe=False):
        folder = work / f"{name}-{label}"
        materialize(folder, source)
        _, ms = run(folder, command + (["--test-runtime"] if probe else []))
        exe = folder / ".lite" / name / (name + ".exe")
        return exe, ms, inspect(exe, probe)

    instrumented, _, check = compile_one("probe", True)
    compile_one("warmup")
    times = []
    for i in range(BUILDS):
        native, ms, info = compile_one(i)
        require(check["instances"] == info["instances"], f"{name} probe changed instances")
        times.append(ms)
    info.update(command=list(map(str, command)), exit=0, build_ms=distribution(times),
                exe_sha256=sha(native.read_bytes()), imports=dependencies(native))
    return native, instrumented, info


def relink(exe, probe):
    # Build one additional image. Never overwrite the tested program or io.obj.
    folder = exe.parent
    shutil.copyfile(FIXTURES / "intervals.c", folder / "intervals.c")
    for name in ("io.c", "lite.h"):
        shutil.copyfile(TOOLS.parent / "runtime" / name, folder / name)
    flags = ["/DLITE_TEST"] if probe else []
    command = ["cl.exe", "/nologo", "/std:c11", "/utf-8", "/W4", "/WX", "/O2", "/Gy", "/MT",
               *flags, "intervals.c", "program.obj", "core.obj", "args.obj", "list.obj", "table.obj",
               "fs.obj", "/Feintervals.exe", "/link", "/MACHINE:X64", "/STACK:67108864",
               "/INCREMENTAL:NO", "/OPT:REF", "/OPT:ICF"]
    if os.environ.get("VSCMD_ARG_TGT_ARCH") != "x64":
        locator = Path(os.environ["ProgramFiles(x86)"]) / "Microsoft Visual Studio/Installer/vswhere.exe"
        vs = run(folder, [locator, "-utf8", "-latest", "-products", "*", "-requires",
                          "Microsoft.VisualStudio.Component.VC.Tools.x86.x64", "-property",
                          "installationPath"])[0].decode("utf-8-sig").strip()
        dev = Path(vs) / "Common7/Tools/VsDevCmd.bat"
        require(dev.is_absolute() and dev.is_file(), "missing MSVC x64 tools")
        # Only the installed developer script and constant flags enter cmd.
        # All project, output and executable paths stay out of the shell.
        command = (f'cmd.exe /d /s /c "call "{dev}" -no_logo -arch=amd64 -host_arch=amd64'
                   f' && {" ".join(command)}"')
    run(folder, command)
    return folder / "intervals.exe"


def launch(folder, exe, args, probe):
    # Redirect stdout to a file, independent of pipe capacity and JSON decoding.
    env = {"SystemRoot": os.environ["SystemRoot"]}
    if probe:
        env["LITE_TEST_COPIES"] = "1"
    with tempfile.TemporaryFile(dir=folder.parent) as out:
        start = time.perf_counter_ns()
        with subprocess.Popen([exe, *args], cwd=folder, env=env, stdin=subprocess.DEVNULL,
                              stdout=out, stderr=subprocess.PIPE) as process:
            try:
                _, err = process.communicate(timeout=180)
            except subprocess.TimeoutExpired:
                process.kill()
                process.communicate()
                raise
            ms = (time.perf_counter_ns() - start) / 1e6
            counters = Counters()
            counters.cb = ctypes.sizeof(counters)
            if not ctypes.windll.psapi.GetProcessMemoryInfo(ctypes.c_void_p(int(process._handle)),
                                                           ctypes.byref(counters), counters.cb):
                raise ctypes.WinError()
        out.seek(0)
        output = out.read()
    require(process.returncode == 0 and counters.peak_working_set,
            f"{exe} {args} exit {process.returncode}: {err!r} {output[-1024:]!r}")
    return output, err, ms, counters.peak_working_set


def totals(err):
    found = re.search(rb"lite:copy bytes=(\d+)\r?\nlite:alloc calls=(\d+) live=0\r?\n\Z", err)
    require(found, f"missing runtime counters or nonzero live count: {err!r}")
    return err[:found.start()], dict(text_copied_bytes=int(found[1]), alloc_calls=int(found[2]), live=0)


def validate_events(output, files, targets, count_only):
    require(output.endswith(b"\n") and b"\r" not in output, "expected LF JSON Lines")
    events = [json.loads(line.decode("utf-8")) for line in output.split(b"\n")[:-1]]
    summary = events.pop()
    require(summary["event"] == "Summary" and summary["version"] == 1 and summary["phase"] == "names"
            and summary["status"] == "ok" and summary["errors"] == 0 and summary["truncated"] is False,
            summary)
    if count_only:
        require(not events, "--count-only emitted events")
        return summary
    counts = Counter(event["event"] for event in events)
    require(set(counts) == {"Module", "Import", "Scope", "Declaration", "Use"}, counts)
    modules = [event for event in events if event["event"] == "Module"]
    paths = [path for m in modules for path in m["files"]]
    require(sorted(path for path in paths if not path.startswith("std.")) == sorted(files)
            and len(paths) == len(set(paths)), f"unexpected project coverage {paths}")
    for target, module in targets.items():
        require(any(m["module"] == module and target in m["targets"] for m in modules),
                f"missing target {target}")
    expected = dict(modules=counts["Module"], files=len(paths), scopes=counts["Scope"],
                    declarations=counts["Declaration"], uses=counts["Use"],
                    deferred=sum(e.get("state") == "deferred" for e in events if e["event"] == "Use"))
    require(all(summary[k] == v for k, v in expected.items()), (expected, summary))
    return summary


def intervals(err, probe, files, mode):
    lines = err.decode("ascii").splitlines()
    values = {}
    if not probe:
        name, hz = lines.pop(0).split()
        require(name == "hz" and int(hz) > 0, err)
        values["clock_hz"] = int(hz)
    starts = {"strings": 0, "file": files, "project": 1}[mode]
    for phase, line in zip(PHASES, lines, strict=True):
        key, count, *data = line.split()
        require(key == phase and int(count) == files + (starts if phase == "build" else 0), err)
        if probe:
            calls, copied = map(int, data)
            values[key] = dict(alloc_calls=calls, text_copied_bytes=copied)
        else:
            ticks, = map(int, data)
            require(ticks >= 0, err)
            values[key] = ticks
    return values


def stats(output, files):
    label, *data = output.decode("ascii").split()
    require(label == "result" and int(data[0]) == len(files), output)
    fields = ("files", "stored_nodes", "names", "name_bytes", "spellings", "first_index_sum")
    result = dict(zip(fields, map(int, data), strict=True))
    require(min(result.values()) >= 0 and result["names"] > 0, result)
    return result


def sample(folder, programs, commands, files, targets=None):
    native, instrumented = programs
    results = {}
    for mode, args in commands.items():
        output, err, _, _ = launch(folder, instrumented, args, True)
        extra, counters = totals(err)
        row = dict(arguments=args, exit=0, stdout=describe(output), process_probe=counters)
        if targets:
            require(not extra, extra)
            row["summary"] = validate_events(output, files, targets, mode == "count_only")
        else:
            row["stats"] = stats(output, files)
            phases = intervals(extra, True, len(files), mode)
            require(phases["lookup"] == dict(alloc_calls=0, text_copied_bytes=0),
                    f"{mode} lookup allocated or copied: {phases}")
            row["phase_probe"] = phases
        row["samples"] = {"process_ms": [], "peak_working_set_bytes": []}
        results[mode] = row

    for i in range(RUNS + 1):
        order = list(commands)
        offset = i % len(order)
        for mode in order[offset:] + order[:offset]:
            row = results[mode]
            output, err, ms, peak = launch(folder, native, commands[mode], False)
            require(describe(output) == row["stdout"], f"{mode}: output changed at sample {i}")
            measurements = dict(process_ms=ms, peak_working_set_bytes=peak)
            if targets:
                require(not err, err)
            else:
                values = intervals(err, False, len(files), mode)
                hz = values.pop("clock_hz")
                require(row.setdefault("clock_hz", hz) == hz, "changed QPC frequency")
                for key, ticks in values.items():
                    measurements[key + "_ticks"] = ticks
            if i:
                for key, value in measurements.items():
                    row["samples"].setdefault(key, []).append(value)
    for row in results.values():
        for key, values in row.pop("samples").items():
            row[key] = distribution(values)
            if key.endswith("_ticks"):
                row[key]["median_ms"] = median(values) * 1000 / row["clock_hz"]
    return results


def compare(name, results):
    full, local, shared = [results[key]["stats"] for key in STRATEGIES]
    for key in full.keys() - {"spellings"}:
        require(full[key] == local[key] == shared[key], f"{name}: strategies disagree on {key}")
    entries = tuple(r["spellings"] for r in (full, local, shared))
    copies = tuple(results[key]["phase_probe"]["build"]["text_copied_bytes"] for key in STRATEGIES)
    require(full["names"] == entries[0] >= entries[1] >= entries[2] and
            full["name_bytes"] == copies[0] >= copies[1] >= copies[2], (name, entries, copies))
    if name == "v03":
        require(entries == (6091, 794, 491) and copies == (29986, 5650, 3589),
                f"historical Name sample changed: {entries}, {copies}")
    if name == "unique":
        require(entries == (6091,) * 3 and copies == (6091 * 6,) * 3
                and full["first_index_sum"] == sum(sum(range(len(range(i, 6091, 6)))) for i in range(6)),
                f"unique-name case changed: {full}, {entries}, {copies}")


def bench_program(lite, work, sources):
    source = {**sources, "lite.toml": manifest({"bench": "cmd.bench"}),
              "src/cmd/bench/main.lite": (FIXTURES / "bench.lite").read_bytes()}
    native, probe, report = build(lite, work, source, "bench")
    timed = relink(native, False)
    report["interval_driver"] = dict(**sizes(timed), exe_sha256=sha(timed.read_bytes()),
                                     imports=dependencies(timed))
    report["fixtures"] = {name: describe((FIXTURES / name).read_bytes())
                          for name in ("bench.lite", "intervals.c")}
    return (timed, relink(probe, True)), report


def identity_checks(lite, work, sources):
    """Use the real A13 drivers, including a zero-hit control for views."""
    folder = work / "identity"
    fixtures = TESTS / "v04_names"
    hits = (fixtures / "views.lite").read_bytes()
    require(hits.count(b"4096") == 1, "expected one hit-count literal in views.lite")
    drivers = {"identity": (fixtures / "identity.lite").read_bytes(),
               "views": hits, "control": hits.replace(b"4096", b"0")}
    negative = {"mixed": "E0104", "forged": "E0604"}
    drivers.update({k: (fixtures / (k + ".lite")).read_bytes() for k in negative})
    module = {p: data for p, data in sources.items() if p.startswith("src/semantics/names/")}
    materialize(folder, {**module, "lite.toml": manifest({key: "cmd." + key for key in drivers}),
                         **{f"src/cmd/{key}/main.lite": data for key, data in drivers.items()}})
    results = {}
    for name, source in drivers.items():
        if name in negative:
            cmd = [lite, "check", "--project", "lite.toml", "--target", name, "--no-gc", "--json"]
            process = subprocess.run(cmd, cwd=folder, capture_output=True, timeout=30)
            codes = [d["code"] for d in json.loads(process.stdout)["diagnostics"]]
            require(process.returncode == 1 and negative[name] in codes, f"{name}: {codes}")
            results[name] = dict(exit=1, source=describe(source), diagnostics=codes)
            continue
        command = [lite, "build", "--project", "lite.toml", "--target", name, "--no-gc", "--test-runtime"]
        run(folder, command)
        exe = folder / ".lite" / name / (name + ".exe")
        output, err, _, _ = launch(folder, exe, [], True)
        extra, counters = totals(err)
        require(not output and not extra, f"unexpected {name} driver output")
        results[name] = dict(command=list(map(str, command)), exit=0, source=describe(source), probe=counters)
    require(results["views"]["probe"] == results["control"]["probe"] and
            results["views"]["probe"]["text_copied_bytes"] == 22,
            "4096 view hits changed allocation/copy counts or the miss copied more than one key")
    return results


def measure(lite, project, work):
    compiler_hash = sha(lite.read_bytes())
    version = run(work, [lite, "--version"])[0].decode().strip()
    require(version == "lite 0.4.0", f"unexpected compiler {version}")
    corpus = inputs(project)
    native, instrumented, binary = build(lite, work, corpus["selfhost"], "resolver")
    # Standalone deployment size. The release kit and sample set are separate artifacts.
    archive = io.BytesIO()
    with zipfile.ZipFile(archive, "w", zipfile.ZIP_DEFLATED) as z:
        z.writestr("resolver.exe", native.read_bytes())
    binary["standalone_zip_bytes"] = archive.tell()
    bench, bench_info = bench_program(lite, work, corpus["selfhost"])
    cases = {}
    for name, sources in corpus.items():
        folder = work / name
        materialize(folder, sources)
        files = sorted(path for path in sources if path.endswith(".lite"))
        case = dict(files=len(files), input_bytes=sum(len(sources[path]) for path in files),
                    inputs={path: describe(data) for path, data in sources.items()})
        if "lite.toml" in sources:
            targets = tomllib.loads(sources["lite.toml"].decode("utf-8-sig"))["targets"]
            args = ["--project", "lite.toml", "--all-targets"]
            modes = {"count_only": [*args, "--count-only"], "events": args}
            runs = sample(folder, (native, instrumented), modes, files, targets)
            require(runs["count_only"]["summary"] == runs["events"]["summary"],
                    f"{name}: count-only and full output differ")
            case.update(targets=targets, resolver=runs)
        strategies = sample(folder, bench, {key: [key, *files] for key in STRATEGIES}, files)
        compare(name, strategies)
        case["strategies"] = strategies
        cases[name] = case
    identity = identity_checks(lite, work, corpus["selfhost"])
    require(sha(lite.read_bytes()) == compiler_hash, "compiler changed during measurement")
    return dict(compiler=version, compiler_sha256=compiler_hash,
                python=platform.python_version(), platform=platform.platform(),
                cpu=platform.processor(), logical_processors=os.cpu_count(),
                builds=BUILDS, runs=RUNS, warmups=1, probe_runs=1,
                methodology=[
                    "One v0.4 resolver, --no-gc. Fresh build directories. Rotating mode order after probe.",
                    "Process launch through exit with redirected stdout. Probe counters are separate runs.",
                    "v03 is b9da20f unchanged, one directory per stem, lexer and parser targets, current std.",
                    "Input bytes and names exclude manifest and embedded std. Resolver Summary includes std.",
                    "Name.Data views from reachable AST nodes. Tree includes Parse, excludes I/O and traversal.",
                    "The parser already copies names. Each tree is released after collecting its Data strings.",
                    "One file-local first-position index and occurrence list per file. Keep all live through build.",
                    "Strings copy each occurrence. File/project use real Pool.InternView. Lookup verifies spelling.",
                    "QPC includes boundary calls. Phase counts exclude teardown. Working set is whole-process peak.",
                    "Unique has six files and 6091 distinct function names. No resolver run for this stress case.",
                ],
                resolver=binary, bench=bench_info, cases=cases, identity_checks=identity)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for flag in ("--lite", "--project", "--out"):
        parser.add_argument(flag, type=lambda value: Path(value).resolve(), required=True)
    for flag in ("--package", "--samples"):
        parser.add_argument(flag, type=Path, help="optional release archive to fingerprint and size")
    args = parser.parse_args()
    args.out.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=args.out.parent, prefix="resolver-cost-") as root:
        result = measure(args.lite, args.project, Path(root))
    result["release_archives"] = {path.name: describe(path.read_bytes())
                                  for path in (args.package, args.samples) if path}
    args.out.write_text(json.dumps(result, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")


if __name__ == "__main__":
    main()
