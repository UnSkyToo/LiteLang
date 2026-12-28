r"""A29 Windows x64 checker measurements, Python 3.11+, run from the repo root.

python -I tools/checker_bench.py --lite target/release/lite.exe \
    --reference target/release/checker-reference.exe \
    --checker selfhost/.lite/checker/checker.exe --out target/v05/bench/a29.json

--quick reduces generated workloads and sample counts. Use --only analysis
--case deep for a single comparison without building anything. --only query
--case v04 measures the frozen Add mutation. --only packages can be run later.
--only build covers the project entry points and the indirect callback.
--only probe builds a checker with test counters and runs the selected inputs.
--only pool and --only sort build their own native controls. Filters repeat.
Only a complete, full-size result qualifies. Exit 1 means unmet checks.
For harness tests without a compiler run python -I tests/checker/bench/test_bench.py.
"""
import argparse
from collections import Counter
import ctypes
from datetime import datetime, timezone
import hashlib
import itertools
import json
import os
from pathlib import Path
import platform
import re
import runpy
from statistics import median
import struct
import subprocess
import sys
import tempfile
import time
import tomllib

ROOT = Path(__file__).resolve().parents[1]
sys.dont_write_bytecode = True
sys.path.insert(0, str(ROOT / "tests/checker"))
from protocol import compare, verify
from protocol.suite import inventory as source_inventory

WORK = ROOT / "target/v05/bench"
FIX = ROOT / "tests/checker/bench"
HISTORY = ROOT / "tests/fixtures/v04"
ENTRY = "src/cmd/resolver/main.lite"
ORDER = "src/semantics/resolve/order.lite"
PROJECT = ["--project", "lite.toml", "--all-targets"]
FAMILIES = list(verify.RANK)
PROJECTS = ("v04", "selfhost")
SYNTHETIC = ("unique", "repeat", "deep", "storm", "indirect")
CASES = PROJECTS + SYNTHETIC
PARTS = ("analysis", "query", "build", "probe", "pool", "sort", "packages")
sizes = runpy.run_path(str(ROOT / "tools/cost_v03.py"))["sizes"]
Counters = runpy.run_path(str(ROOT / "tools/parse_bench.py"))["Counters"]


def require(ok, message):
    if not ok:
        raise ValueError(message)


def describe(data):
    return dict(bytes=len(data), sha256=hashlib.sha256(data).hexdigest())


def fingerprint(path):
    with path.open("rb") as stream:
        return dict(bytes=path.stat().st_size, sha256=hashlib.file_digest(stream, "sha256").hexdigest())


def inventory(sources):
    return {name: describe(data) for name, data in sources.items()}


def materialize(folder, sources):
    for name, data in sources.items():
        path = folder / name
        path.parent.mkdir(exist_ok=True, parents=True)
        path.write_bytes(data)


def project(root):
    return {p.relative_to(root).as_posix(): p.read_bytes()
            for p in [root / "lite.toml", *sorted((root / "src").rglob("*.lite"))] if p.is_file()}


def history():
    path = ROOT / "dist/history-0.4.0/resolve.json"
    expected = json.loads((HISTORY / "inventory.json").read_bytes())
    require(fingerprint(path) == expected["reports"]["resolve.json"], "changed resolver baseline")
    return json.loads(path.read_bytes())


def toolchain(lite):
    info = dict(python_exe=sys.executable, llvm_driver=fingerprint(ROOT / "tools/llvm.py"),
                msvc_version=os.getenv("VCToolsVersion"), sdk_version=os.getenv("WindowsSDKVersion"),
                LITE_LLC_set="LITE_LLC" in os.environ, LITE_PYTHON_set="LITE_PYTHON" in os.environ)
    if not info["LITE_LLC_set"]:
        for root in list(lite.parents)[:2]:
            dll = root / "llvm/llvmlite/binding/llvmlite.dll"
            if dll.is_file():
                info.update(backend="llvmlite 0.46.0 / LLVM 20.1.8 (driver checked at build)",
                            dll=str(dll), **fingerprint(dll))
                return info
    info["backend"] = "llc"
    return info


def inputs(name, quick):
    if name in PROJECTS:
        sources = project((HISTORY if name == "v04" else ROOT) / "selfhost")
        targets = ["lexer", "parser", "resolver"]
        if name == "v04":
            require(inventory(sources) == history()["cases"]["selfhost"]["inputs"],
                    "frozen dd9983c project differs from measured v0.4.0 inputs")
        else:
            targets.append("checker")
        spec = tomllib.loads(sources["lite.toml"].decode("utf-8-sig"))
        require(spec["project"]["source"] == "src"
                and spec["targets"] == {t: "cmd." + t for t in targets}, "unexpected selfhost manifest")
        return sources, sorted(targets), {}
    if name in ("unique", "repeat"):
        count = 8 if quick else 1024
        # Same nominal declarations, body count, spelling widths and input bytes.
        # Vary only the number of distinct Box<T> instantiations in signatures.
        rows = ["type Box<T> { T Value; }"]
        rows.extend(f"type Tag{i:04} {{ int Value; }}" for i in range(count))
        for i in range(count):
            t = f"Box<Tag{i if name == 'unique' else 0:04}>"
            rows.append(f"{t} Pass{i:04}({t} x) {{ return x; }}")
        rows.append("int Main() { return 0; }")
        meta = dict(tags=count, distinct_boxes=count if name == "unique" else 1)
    elif name == "deep":
        depth = 6 if quick else 48
        t = "List<" * depth + "int" + ">" * depth
        rows = [f"{t} Echo({t} value) {{ return value; }}", "int Main() { return 0; }"]
        meta = dict(depth=depth)
    elif name == "storm":
        count = 5 if quick else 512
        rows = [f"int Broken{i:04}() {{ return true; }}" for i in range(count)]
        rows.append("int Main() { return 42; }")
        meta = dict(independent_errors=count)
    else:
        require(name == "indirect", name)
        count = 37 if quick else 1000000
        source = (FIX / "indirect.lite").read_bytes()
        require(source.count(b"1000000") == 1, "changed indirect loop bound")
        return {"main.lite": source.replace(b"1000000", str(count).encode())}, ["main"], dict(
            calls=count, expected_exit=(17 + count * 3) % 251)
    return {"main.lite": ("\n".join(rows) + "\n").encode()}, ["main"], meta


def sort_variant(frozen, mode):
    """Change only the comparator in the frozen resolver's merge sort."""
    if mode == "direct":
        return frozen
    text = frozen[ORDER].decode()
    prefix, sort = text.split("void Sort(")
    signature, sort = sort.split(") {", 1)
    kind, param, call, arg = "", "borrow fn(Order, Order) -> bool", "less", "Before"
    capture = ""
    if mode == "object":
        prefix += """interface CompareOrder { bool Less(Order a, Order b); }
type ByLocation : CompareOrder {
    bool Reverse;
    pub bool Less(Order a, Order b) {
        if (this.Reverse) { return Before(b, a); }
        return Before(a, b);
    }
}
"""
        kind, param, call, arg = "<borrow C>", "C", "less.Less", "ByLocation(false)"
    elif mode == "function":
        param = "fn(Order, Order) -> bool"
    elif mode == "lambda":
        arg = "(a, b) => Before(a, b)"
    else:
        capture = f"let reverse = {str(mode == 'reverse').lower()};\n    "
        arg = "[reverse] (a, b) => { if (reverse) { return Before(b, a); } return Before(a, b); }"
    require(sort.count("Before(") == 2 and sort.count("Sort(") == 3, "changed merge sort")
    sort = sort.replace("Before(", call + "(").replace("first, middle);", "first, middle, less);")
    sort = sort.replace("middle, limit);", "middle, limit, less);").replace(
        "Sort(mut rows, mut left, 0, count);", capture + f"Sort(mut rows, mut left, 0, count, {arg});")
    bound = " where C : CompareOrder" if kind else ""
    code = prefix + f"void Sort{kind}({signature}, {param} less){bound} {{" + sort
    return {**frozen, ORDER: code.encode()}


def launch(row, folder, argv, output, probe=False):
    # Always use regular files. Pipe back-pressure and JSON decoding would
    # otherwise enter the measurement, especially for the all-target stream.
    env = os.environ.copy()
    for key in ("LITE_TEST_COPIES", "LITE_TEST_LIST"):
        env.pop(key, None)
    if probe:
        env.update(LITE_TEST_COPIES="1", LITE_TEST_LIST="1")
    row.update(command=list(map(str, argv)), cwd=str(folder), utc=datetime.now(timezone.utc).isoformat())
    with output.open("wb") as out, tempfile.TemporaryFile(dir=output.parent) as err:
        start = time.perf_counter_ns()
        with subprocess.Popen(argv, cwd=folder, env=env, stdin=subprocess.DEVNULL,
                              stdout=out, stderr=err) as proc:
            try:
                proc.wait(timeout=600)
            except subprocess.TimeoutExpired:
                proc.kill()
                proc.wait()
                row["timeout"] = True
            row.update(exit=proc.returncode, elapsed_ns=time.perf_counter_ns() - start)
            if os.name == "nt":
                mem = Counters()
                mem.cb = ctypes.sizeof(mem)
                if ctypes.windll.psapi.GetProcessMemoryInfo(
                        ctypes.c_void_p(int(proc._handle)), ctypes.byref(mem), mem.cb):
                    row["peak_working_set_bytes"] = mem.peak_working_set
        err.seek(0)
        error = err.read()
    row["stdout"] = fingerprint(output)
    row["stderr"] = dict(**describe(error), head=error[:2048].decode("utf-8", "replace"))
    require(not row.get("timeout"), "process timed out")
    require(row.get("peak_working_set_bytes"), "Windows peak working set unavailable")
    if probe:
        match = re.fullmatch(rb"lite:copy bytes=(\d+)\r?\nlite:list copies=(\d+) retains=(\d+) "
                             rb"releases=(\d+)\r?\nlite:alloc calls=(\d+) live=(\d+)\r?\n", error)
        require(match, f"invalid probe counters: {error[:512]!r}")
        row["probe"] = dict(zip(("text_copied_bytes", "list_copied_elements", "list_retains",
                                "list_releases", "alloc_calls", "live"), map(int, match.groups())))
        require(not row["probe"]["live"], "live blocks at exit")
    else:
        require(not error, f"unexpected stderr (exit {row['exit']}): {row['stderr']['head']}")


def check_exit(row, output, expected):
    if row["exit"] != expected:
        with output.open("rb") as stream:
            head = stream.read(1024).decode("utf-8", "replace")
        raise ValueError(f"exit {row['exit']}, expected {expected}: {head}")


def inspect_build(folder, target, probe):
    generated = folder / ".lite" / target
    exe = (folder if target == "main" else generated) / (target + ".exe")
    ir = (generated / "program.ll").read_bytes()
    manifest = (generated / "instances.json").read_bytes()
    instances = json.loads(manifest)
    require(instances and len(set(i["symbol"] for i in instances)) == len(instances),
            "empty or duplicate native instances")
    require(not any(i["requires_gc"] for i in instances) and b"@lite_gc_" not in ir
            and (b"@lite_report(" in ir) == probe, "unexpected GC or probe mode")
    return exe, dict(**sizes(exe), sha256=fingerprint(exe)["sha256"], ir=describe(ir),
                     instances=describe(manifest), instance_count=len(instances),
                     generic_instances=sum(bool(i["type_arguments"]) for i in instances),
                     indirect_ir_sites=len(re.findall(rb"\bcall [^\n(]*%[\w.]+\(", ir)),
                     objects=sorted(p.name for p in generated.glob("*.obj")))


def validate_stream(path, inputs, count_only, meta):
    """Verify accounting once per byte-identical stream. Never sort operations."""
    targets = sorted(inputs.targets)
    counts = Counter(dict.fromkeys(FAMILIES, 0))
    by_target = {t: Counter() for t in targets}
    digests = {t: hashlib.sha256() for t in targets}
    statuses, edges = Counter(), Counter()
    summary, last = None, -1
    errors = meta.get("independent_errors", 0)
    with path.open("rb") as stream:
        for line, raw in enumerate(stream, 1):
            require(summary is None, f"line {line}: event after Summary")
            event = verify.decode(raw)
            family = event["event"]
            if family == "Summary":
                summary = event
                continue
            require(not count_only and family in FAMILIES and FAMILIES.index(family) >= last,
                    f"line {line}: unexpected {family}")
            last = FAMILIES.index(family)
            counts[family] += 1
            scope = event["targets"]
            require(scope and sorted(set(scope)) == scope and set(scope) <= by_target.keys(),
                    f"line {line}: unexpected targets {scope}")
            inputs.span(event, scope, nested=False, point=True)
            if family in ("Body", "Expression", "Effects", "Binding"):
                status = event["status"]
                require(status in ("known", "error", "blocked", "unchecked"), f"bad status {status}")
                statuses[f"{family}.{status}"] += 1
                require(errors or status == "known", f"line {line}: {family} {status} on valid input")
            elif family == "CallEdge":
                edges[event["kind"]] += 1
            elif family == "Diagnostic" and errors:
                require(event["code"] == "E0104", f"unexpected storm diagnostic {event}")
            data = canonical({k: v for k, v in event.items() if k != "targets"})
            for t in scope:
                by_target[t][family] += 1
                digests[t].update(data)
    require(summary, "missing Summary")
    verify.check_summary(summary, inputs, int(bool(errors)))
    reported = summary["counts"]
    if errors:
        require(summary["status"] == "error" and 0 < summary["errors"] <= errors
                and summary["truncated"] == (summary["errors"] < errors),
                f"unaccounted storm errors: {summary}")
    else:
        require(min(reported[k] for k in ("Declaration", "Body", "Expression", "Instance", "Effects")) > 0,
                f"incomplete success: {summary}")
    stats = summary["stats"]
    require(errors or stats["types"] and stats["blocks"], f"incomplete counters: {stats}")
    if not count_only:
        require(reported == dict(counts) and statuses["Binding.blocked"] == summary["blocked"],
                f"events {dict(counts)}, blocked {statuses['Binding.blocked']} differ from {summary}")
        require(all(c["Declaration"] and c["Body"] for c in by_target.values()), "empty target")
        if "calls" in meta:
            require(edges["indirect"] > 0, "no indirect callback edge")
    return dict(summary=summary, statuses=statuses, edge_kinds=edges, by_target=by_target,
                target_sha256={t: h.hexdigest() for t, h in digests.items()} if not count_only else {})


def canonical(event):
    return json.dumps(event, sort_keys=True, separators=(",", ":"), allow_nan=False).encode() + b"\n"


def projected(path, targets):
    # Use the independent A21 projection. Declaration traversal can differ.
    # Access and Cleanup sequences in a given body must stay in execution order.
    with path.open("rb") as stream:
        rows = [verify.decode(raw) for raw in stream]
    rows.pop()  # already validated Summary
    return {target: compare.project(rows, target)[0] for target in targets}


def first_difference(left, right):
    def lines(path):
        with path.open("rb") as stream:
            yield from enumerate(stream, 1)

    def show(row):
        return None if row is None else dict(line=row[0], event=row[1][:2048].decode("utf8", "replace"))

    for a, b in itertools.zip_longest(lines(left), lines(right)):
        if not a or not b or a[1] != b[1]:
            return dict(left=show(a), right=show(b))
    return None


def check_query(path, command, budget, targets, broken):
    data = path.read_bytes()
    require(data.endswith(b"\n") and len(data) <= budget, f"{len(data)} bytes for {budget} budget")
    obj = json.loads(data.decode("utf8"))
    require(obj["version"] == 2 and obj["command"] == command and sorted(obj["targets"]) == targets
            and obj["coverage"] and obj["result"], "incomplete v2 response")
    if broken and command == "type":
        require(all(s in data for s in (b"bool", b"string", b"E0104")), "missing Add error evidence")
    return obj


# An unsuccessful observation remains in the report. Never compute a valid
# median by dropping samples which timed out, changed output or failed a check.
class Bench:
    def __init__(self, args, work):
        self.args, self.work = args, work
        self.builds, self.runs = (1, 2) if args.quick else (5, 21)
        self.rows, self.failures, self.skipped, self.table = {}, [], [], {}
        self.order = 0
        self.report = dict(
            schema=1, benchmark="A29", quick=args.quick, builds=self.builds, runs=self.runs,
            warmups=1, probe_runs=1, started=datetime.now(timezone.utc).isoformat(),
            python=sys.version, platform=platform.platform(), machine=platform.machine(),
            cpu=platform.processor(), processors=os.cpu_count(), invocation=sys.argv,
            harness=fingerprint(Path(__file__)), protocol=fingerprint(ROOT / "tests/checker/protocol.md"),
            clock=str(time.get_clock_info("perf_counter")), series=self.rows,
            comparison=self.table, unmet=self.failures, not_compared=self.skipped,
            inputs={}, tools={}, cross_checks={}, methodology=[
                "Cold is the first invocation per command and doubles as warmup. OS caches are not flushed.",
                "Hot samples are fresh processes in rotating order. Builds use fresh source directories.",
                "Wall time covers launch through exit, redirected files, no parsing. Peak is the Windows "
                "working set of the measured process, excluding compiler subprocesses.",
                "Same v0.5 tools and --no-gc for both source snapshots. Source bytes exclude manifest and std.",
                "Count-only includes summary encoding. Event time includes analysis and full serialization.",
                "Runtime probes use separate --test-runtime images. Calls include realloc. Text bytes and "
                "list elements count explicit copies only. They exclude compiler and OS allocations.",
                "Per-target comparison uses A21 projection, preserving access and cleanup order. Internal pool/CFG "
                "counts are reported separately. This accounting check does not replace A19 or A21.",
            ])

    def attempt(self, key, fn):
        try:
            return fn()
        except (OSError, ValueError, KeyError, IndexError, TypeError, AttributeError, struct.error,
                RuntimeError, subprocess.SubprocessError) as e:
            self.failures.append(dict(item=key, reason=f"{type(e).__name__}: {e}"))
            return None

    def sample(self, key, phase, folder, argv, expected=0, probe=False):
        series = self.rows.setdefault(key, dict(samples=[]))
        self.order += 1
        row = dict(phase=phase, order=self.order, expected_exit=expected, valid=False)
        series["samples"].append(row)
        out = self.work / (key + (".first" if phase == "cold" else ".out"))
        launch(row, folder, argv, out, probe)
        check_exit(row, out, expected)
        return row, out

    def series(self, jobs):
        # Keep the first stream for diffs. Rotate launch order each round.
        for i in range(self.runs + 1):
            names = list(jobs)
            for key in names[i % len(names):] + names[:i % len(names)]:
                folder, argv, expected, validator = jobs[key]

                def one():
                    row, path = self.sample(key, "hot" if i else "cold", folder, argv, expected)
                    group = self.rows[key]
                    if i == 0:
                        group["evidence"] = validator(path)
                    elif row["stdout"] != group["samples"][0]["stdout"]:
                        diff = first_difference(self.work / (key + ".first"), path)
                        raise ValueError(f"output changed: {diff}")
                    row["valid"] = True
                    return True

                if not self.attempt(key, one):
                    del jobs[key]
            if not jobs:
                break

    def build(self, key, sources, target, probe=False):
        entry = ["main.lite"] if target == "main" else ["--project", "lite.toml", "--target", target]
        argv = [self.args.lite, "build", *entry, "--no-gc"]
        if probe:
            argv.append("--test-runtime")
        info = inventory(sources)
        require(self.report["inputs"].setdefault(key, info) == info, f"source changed for {key}")
        series = key + (".instrument" if probe else ".build")
        for i in range(1 if probe else self.builds + 1):
            folder = self.work / f"{series}-{i}"
            materialize(folder, sources)
            row, _ = self.sample(series, "instrument" if probe else ("hot" if i else "cold"), folder, argv)
            exe, image = inspect_build(folder, target, probe)
            row["image"] = image
            if key == "indirect" and image["indirect_ir_sites"] == 0:
                self.skipped.append(f"{series} {i}: no indirect site visible in emitted IR")
            group = self.rows[series]
            # PE timestamps can vary. The instance manifest and code size must not.
            shape = {k: image[k] for k in ("instances", "text_bytes", "exe_bytes", "instance_count")}
            require(group.setdefault("shape", shape) == shape, "native build changed across repetitions")
            normal = self.rows.get(key + ".build", {}).get("shape")
            instrument = self.rows.get(key + ".instrument", {}).get("shape")
            if instrument and normal:
                require(normal["instances"] == instrument["instances"], "probe changed native instances")
            if key == "selfhost.checker" and not probe:
                provided = self.report["tools"].get("checker")
                require(provided and all(image[k] == provided[k] for k in ("exe_bytes", "text_bytes")),
                        "supplied checker size differs from fresh build")
            row["valid"] = True
        return exe

    def probe(self, key, folder, argv, expected=0, validator=None):
        row, path = self.sample(key + ".probe", "probe", folder, argv, expected, True)
        if validator:
            self.rows[key + ".probe"]["evidence"] = validator(path)
        if key in self.rows:
            require(row["stdout"] == self.rows[key]["samples"][0].get("stdout"), "probe changed stdout")
        else:
            self.skipped.append(key + ": no matching non-instrumented output")
        row["valid"] = True
        return row["probe"]

    def analyze(self, name, folder, inputs, meta, instrument):
        targets = sorted(inputs.targets)
        entry = PROJECT if name in PROJECTS else ["main.lite"]
        expected = int(name == "storm")
        jobs = {}
        for tool in ("reference", "checker"):
            for mode in ("count", "events"):
                count = mode == "count"
                args = [*entry, "--no-gc", *(["--count-only"] if count else [])]
                key = f"{name}.{tool}.{mode}"

                def validate(path, count=count):
                    return validate_stream(path, inputs, count, meta)

                if "analysis" in self.parts:
                    jobs[key] = folder, [getattr(self.args, tool), *args], expected, validate
        if jobs:
            self.series(jobs)
            for tool in ("reference", "checker"):
                key = f"{name}.{tool}"
                a, b = (self.rows[key + "." + m].get("evidence") for m in ("count", "events"))
                if not a or not b:
                    self.skipped.append(key + ": mode comparison missing valid stream")
                elif a["summary"] != b["summary"]:
                    self.failures.append(dict(item=key, reason="count-only and event summaries differ"))
            left, right = name + ".reference.events", name + ".checker.events"
            a, b = (self.rows[k].get("evidence") for k in (left, right))
            if not a or not b:
                self.skipped.append(name + ": cross-check missing valid stream")
            else:
                checks = self.report["cross_checks"][name] = {}
                changed = [t for t in targets if a["target_sha256"][t] != b["target_sha256"][t]]
                if changed:
                    lhs, rhs = (projected(self.work / (k + ".first"), changed) for k in (left, right))
                for target in targets:
                    diff = compare.difference(lhs[target], rhs[target]) if target in changed else None
                    checks[target] = dict(same_traversal=target not in changed, same_facts=diff is None)
                    if diff:
                        self.failures.append(dict(item=name, target=target,
                                                  reason="reference/checker events differ", first=diff))
                diff = compare.summary_difference(a["summary"], b["summary"])
                if diff:
                    self.failures.append(dict(item=name, reason="reference/checker summaries differ", first=diff))
        if instrument:
            for mode in ("count", "events"):
                count = mode == "count"
                key = f"{name}.checker.{mode}"
                argv = [instrument, *entry, "--no-gc", *(["--count-only"] if count else [])]
                self.attempt(key + ".probe", lambda: self.probe(
                    key, folder, argv, expected, lambda p: validate_stream(p, inputs, count, meta)))
            a, b = (self.rows[f"{name}.checker.{m}.probe"].get("evidence") for m in ("count", "events"))
            if a and b:
                require(a["summary"] == b["summary"], "instrumented modes disagree")
        elif "probe" in self.parts:
            self.skipped.append(name + ": checker probe build unavailable")

    def queries(self, name, sources, targets):
        original = sources[ENTRY]
        require(original.count(b"inputs.Add(arg)") == 1, "cannot uniquely locate inputs.Add(arg)")
        start = original.index(b"inputs.Add(arg)") + len(b"inputs.")
        jobs = {}
        for broken in (False, True):
            key = name + (".broken" if broken else ".clean")
            data = original.replace(b"inputs.Add(arg)", b"inputs.Add(true)") if broken else original
            self.report["inputs"][key] = {ENTRY: describe(data), "base": name}
            folder = self.work / key
            materialize(folder, {**sources, ENTRY: data})
            for command, budget in (("type", 4096), ("context", 16384)):
                offset = start + (4 if command == "type" else 0)
                args = ["--why"] if command == "type" else ["--intent", "inspect"]
                argv = [self.args.lite, command, *PROJECT, "--no-gc", "--file", ENTRY, "--offset",
                        str(offset), *args, "--max-bytes", str(budget), "--json", "--json-version", "2"]

                def validate(path, command=command, budget=budget, broken=broken):
                    return check_query(path, command, budget, targets, broken)

                jobs[key + "." + command] = folder, argv, int(broken), validate
        self.series(jobs)

    def native(self, name, sources, commands):
        folder = self.work / name
        folder.mkdir(exist_ok=True)
        exe = self.attempt(name + ".build", lambda: self.build(name, sources, "main"))
        if exe:
            self.series({name + "." + mode: (folder, [exe, *args], expected, silent)
                         for mode, (args, expected) in commands.items()})
        else:
            self.skipped.append(name + ": native runs blocked by build")
        probe = self.attempt(name + ".instrument", lambda: self.build(name, sources, "main", True))
        if probe:
            for mode, (args, expected) in commands.items():
                key = name + "." + mode
                self.attempt(key + ".probe", lambda: self.probe(key, folder, [probe, *args], expected, silent))
        else:
            self.skipped.append(name + ": native probes blocked by build")

    def pool(self):
        count = 32 if self.args.quick else 8192
        driver = (FIX / "pool.lite").read_bytes()
        require(driver.count(b"8192") == 1, "changed pool loop bound")
        implementation = (ROOT / "selfhost/src/semantics/check/pool.lite").read_bytes()
        sources = {"main.lite": implementation + b"\n" + driver.replace(b"8192", str(count).encode())}
        self.report["pool_keys"] = count
        self.native("pool", sources, {mode: ([str(i)], 0) for i, mode in enumerate(
            ("prepare", "first", "hit", "lookup"))})

    def sort(self):
        frozen, _, _ = inputs("v04", False)
        folder = self.work / "sort"
        materialize(folder, frozen)
        jobs, probes = {}, {}
        for mode in ("direct", "object", "function", "lambda", "borrow", "reverse"):
            key = "sort." + mode
            sources = sort_variant(frozen, mode)
            exe = self.attempt(key, lambda: self.build(key, sources, "resolver"))
            if exe:
                jobs[key] = folder, [exe, *PROJECT], 0, names_summary
            probe = self.attempt(key + ".instrument", lambda: self.build(key, sources, "resolver", True))
            if probe:
                probes[key] = probe
        self.series(jobs)
        for key, probe in probes.items():
            self.attempt(key + ".probe", lambda: self.probe(key, folder, [probe, *PROJECT], 0, names_summary))
        baseline = self.work / "sort.direct.first"
        require(self.rows["sort.direct"].get("evidence"), "no valid direct merge sort output")
        for key in jobs:
            diff = first_difference(baseline, self.work / (key + ".first"))
            if key == "sort.reverse":
                self.report["reverse_control"] = diff
                require(diff, "reverse comparator produced identical output")
            elif diff:
                self.failures.append(dict(item=key, reason="merge sort changed output", first=diff))

    def packages(self):
        versions = self.report["packages"] = {}
        frozen = json.loads((HISTORY / "inventory.json").read_bytes())["packages"]
        for stem in ("lite", "lite-samples"):
            for version in ("0.4.0", "0.5.0"):
                path = ROOT / f"dist/{stem}-{version}-windows-x64.zip"
                if path.is_file():
                    versions[path.name] = fingerprint(path)
                    if version == "0.4.0" and versions[path.name] != frozen[path.name]:
                        self.failures.append(dict(item=path.name, reason="frozen package changed"))
                else:
                    self.skipped.append(path.name + ": missing deployment package")
        require(len(versions) == 4, "deployment package comparison incomplete")

    def run_case(self, name, instrument):
        sources, targets, meta = inputs(name, self.args.quick)
        if name == "v04":
            self.report["frozen_input"] = dict(revision="dd9983c",
                                                manifest=fingerprint(ROOT / "dist/history-0.4.0/resolve.json"))
        self.report["inputs"][name] = inventory(sources)
        self.report.setdefault("workloads", {})[name] = dict(
            files=len(sources) - int(name in PROJECTS), targets=targets, **meta,
            source_bytes=sum(len(data) for path, data in sources.items() if path.endswith(".lite")))
        if self.parts & {"analysis", "probe"}:
            folder = self.work / name
            materialize(folder, sources)
            expected = (source_inventory(sources, {t: "cmd." + t for t in targets}, "src")
                        if name in PROJECTS else source_inventory(sources, {"main": "main"}))
            self.attempt(name + ".analysis", lambda: self.analyze(name, folder, expected, meta, instrument))
            require(all((folder / k).read_bytes() == data for k, data in sources.items()),
                    f"{name}: measured source files changed")
        if name in PROJECTS:
            if "query" in self.parts:
                self.attempt(name + ".query", lambda: self.queries(name, sources, targets))
            if "build" in self.parts:
                for target in targets:
                    key = name + "." + target
                    self.attempt(key, lambda: self.build(key, sources, target))
        elif name == "indirect" and "build" in self.parts:
            self.native(name, sources, {"run": ([], meta["expected_exit"])})
        require(inputs(name, self.args.quick)[0] == sources, f"{name} inputs changed during measurement")

    def collect(self):
        self.parts = set(self.args.only or PARTS)
        cases = set(self.args.case or CASES)
        if self.args.quick and not self.args.only:
            self.parts = {"analysis", "query"} if self.args.case else {"analysis", "build", "pool"}
            if not self.args.case:
                cases = set(SYNTHETIC)
        if self.args.case:
            self.parts -= {"pool", "sort", "packages"}
        if self.args.quick:
            self.skipped.append("quick: reduced workloads and samples, ineligible for full acceptance")
        self.skipped += ["part: " + p for p in PARTS if p not in self.parts]
        self.skipped += ["case: " + n for n in CASES if n not in cases]
        self.report["selection"] = dict(parts=sorted(self.parts), cases=sorted(cases))
        self.report["limits"] = [
            "No v0.4 checker existed. Comparisons below vary source snapshots under one toolchain.",
            "No wall-time attribution within checker passes, hardware instruction counts or Rust allocator probe.",
            "Process medians include filesystem and process startup noise. Regressions require review.",
            "Fresh checker sizes and probe output are checked. Size equality alone cannot prove provenance.",
        ]
        self.report["toolchain"] = self.attempt("toolchain", lambda: toolchain(self.args.lite))
        tools = self.report["tools"]
        for label in ("lite", "reference", "checker"):
            path = getattr(self.args, label)
            tools[label] = self.attempt(label, lambda: dict(path=str(path), **fingerprint(path), **sizes(path)))
        if tools["reference"] and tools["checker"] and tools["reference"]["sha256"] == tools["checker"]["sha256"]:
            self.failures.append(dict(item="tools", reason="reference and checker images are identical"))
        self.attempt("compiler", self.version)
        self.report["std"] = inventory({p.name: p.read_bytes() for p in sorted((ROOT / "std").glob("*.lite"))})
        instrument = None
        if "probe" in self.parts:
            instrument = self.attempt("checker.instrument", lambda: self.build(
                "selfhost.checker", inputs("selfhost", False)[0], "checker", True))
        for name in CASES:
            if name in cases and (self.parts & {"analysis", "probe"} or
                                  name in PROJECTS and self.parts & {"build", "query"} or
                                  name == "indirect" and "build" in self.parts):
                self.attempt(name, lambda: self.run_case(name, instrument))
        for label in ("pool", "sort", "packages"):
            if label in self.parts:
                self.attempt(label, getattr(self, label))
        require(self.report["std"] == inventory({p.name: p.read_bytes() for p in sorted((ROOT / "std").glob("*.lite"))}),
                "standard library changed during measurement")
        for label, tool in tools.items():
            if tool:
                path = Path(tool["path"])
                if self.attempt(label, lambda: fingerprint(path)) != {k: tool[k] for k in ("bytes", "sha256")}:
                    self.failures.append(dict(item=label, reason="executable changed during measurement"))
        require(self.rows or "packages" in self.parts, "selection contains no measurements")

    def version(self):
        out = subprocess.check_output([self.args.lite, "--version"], timeout=10).decode().strip()
        self.report["compiler"] = out
        require(out == "lite 0.5.0", f"unexpected compiler {out}")

    def finish(self):
        # Preserve raw observations even when one condition is unmet.
        for key, series in self.rows.items():
            rows = series["samples"]
            hot = [r for r in rows if r["phase"] == "hot"]
            n = self.builds if key.endswith(".build") else self.runs
            if rows[0]["phase"] != "cold":
                continue
            result = self.table[key] = dict(valid=len(hot) == n and all(r.get("valid") for r in rows))
            if len(hot) != n:
                self.skipped.append(f"{key}: {len(hot)}/{n} hot samples")
            if not result["valid"]:
                continue
            result.update(cold_ms=rows[0]["elapsed_ns"] / 1e6,
                          hot_median_ms=median(r["elapsed_ns"] for r in hot) / 1e6,
                          peak_working_set_bytes_median=median(r["peak_working_set_bytes"] for r in hot),
                          peak_working_set_bytes_max=max(r["peak_working_set_bytes"] for r in rows),
                          stdout_bytes=rows[0]["stdout"]["bytes"])
            if "shape" in series:
                result.update(series["shape"])
            evidence = series.get("evidence") or {}
            if "summary" in evidence:
                s = evidence["summary"]
                result.update(s["stats"], files=s["files"], declarations=s["counts"]["Declaration"],
                              bodies=s["counts"]["Body"], instances=s["counts"]["Instance"],
                              call_edges=s["counts"]["CallEdge"], errors=s["errors"], blocked=s["blocked"],
                              statuses=evidence["statuses"], truncated=s["truncated"],
                              edge_kinds=evidence["edge_kinds"], event_rows=sum(s["counts"].values()))
                volume = self.report["workloads"][key.split(".")[0]]["source_bytes"]
                result.update(source_bytes=volume, hot_ns_per_source_byte=result["hot_median_ms"] * 1e6 / volume)
            probe = self.rows.get(key + ".probe", {}).get("samples", [])
            if probe and probe[0].get("valid"):
                result.update(probe[0]["probe"])
        pairs = self.report["paired"] = {}
        for name in self.table:
            if name.startswith("v04."):
                self.compare(pairs, name, "selfhost." + name[4:])
            if ".reference." in name:
                self.compare(pairs, name, name.replace(".reference.", ".checker."))
            if name.startswith("sort.") and name not in ("sort.direct", "sort.direct.build"):
                baseline = "sort.direct.build" if name.endswith(".build") else "sort.direct"
                self.compare(pairs, baseline, name)
            if name.endswith(".count"):
                self.compare(pairs, name, name.removesuffix("count") + "events")
            if name.startswith("unique."):
                self.compare(pairs, name, "repeat." + name[7:])
        if "pool" in getattr(self, "parts", set()):
            self.report["methodology"].append(
                "Pool deltas subtract process medians and probe totals. Prepare builds leaves and argument "
                "lists. First adds constructed types. Hit and lookup repeat and verify their identities. "
                "Deltas include verification and can be negative due to noise.")
            for a, b in (("prepare", "first"), ("first", "hit"), ("first", "lookup")):
                self.compare(pairs, "pool." + a, "pool." + b)
        if not self.rows and not self.report.get("packages") and not self.failures:
            self.failures.append(dict(item="selection", reason="no observations"))
        self.report.update(finished=datetime.now(timezone.utc).isoformat(),
                           ok=not self.failures, complete=not self.failures and not self.skipped,
                           first_difference=next(iter(self.failures), None))

    def compare(self, pairs, a, b):
        left, right = self.table.get(a), self.table.get(b)
        if not left or not right or not left["valid"] or not right["valid"]:
            self.skipped.append(f"{a} / {b}: missing valid pair")
            return
        delta = {k: right[k] - v for k, v in left.items() if type(v) in (int, float) and k in right}
        pairs[f"{a} -> {b}"] = dict(delta=delta, hot_ratio=right["hot_median_ms"] / left["hot_median_ms"],
                                    input_changed=a.split(".")[0] != b.split(".")[0]
                                    or a.startswith("sort.") and a.endswith(".build"))


def silent(path):
    require(not path.stat().st_size, "unexpected native stdout")


def names_summary(path):
    with path.open("rb") as stream:
        last = None
        for last in stream:
            pass
    summary = json.loads(last or b"{}")
    require(summary.get("event") == "Summary" and summary["phase"] == "names" and summary["status"] == "ok"
            and not summary["truncated"] and not summary["errors"], f"bad resolver summary {summary}")
    return dict(names=summary)


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    for flag in ("lite", "reference", "checker", "out"):
        parser.add_argument("--" + flag, type=lambda v: Path(v).resolve(), required=True)
    parser.add_argument("--quick", action="store_true",
                        help="1 build, 2 runs, smaller inputs. Default quick subset is synthetic + pool.")
    parser.add_argument("--case", choices=CASES, action="append",
                        help="repeat to select workloads for analysis, query, build or probe")
    parser.add_argument("--only", choices=PARTS, action="append", help="repeat to select measurement parts")
    args = parser.parse_args()
    if args.case and set(args.only or []) & {"pool", "sort", "packages"}:
        parser.error("pool, sort and packages use fixed inputs, omit --case")
    if args.out in (args.lite, args.reference, args.checker):
        parser.error("--out cannot replace a measured tool")
    args.out.parent.mkdir(parents=True, exist_ok=True)
    WORK.mkdir(exist_ok=True, parents=True)
    with tempfile.TemporaryDirectory(dir=WORK) as root:
        bench = Bench(args, Path(root))
        bench.attempt("measurement", bench.collect)
        bench.finish()
        args.out.write_text(json.dumps(bench.report, ensure_ascii=False, indent=2) + "\n", encoding="utf8")
        print(json.dumps(dict(out=str(args.out), ok=bench.report["ok"], complete=bench.report["complete"],
                              unmet=len(bench.failures), not_compared=len(bench.skipped),
                              first_difference=bench.report["first_difference"]), ensure_ascii=True))
        return int(bool(bench.failures))


if __name__ == "__main__":
    sys.exit(main())
