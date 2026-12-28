"""A20: build and compare three real compiler refactorings on Windows x64.

python -I tools/practice_v05.py --lite target/release/lite.exe
All builds, inputs, and measurements stay in a fresh target/v05/practice run.
"""
import argparse
import ctypes
from itertools import zip_longest
import json
import os
from pathlib import Path
import re
import runpy
import subprocess
import tempfile
import textwrap
import time

ROOT = Path(__file__).resolve().parents[1]
WORK = ROOT / "target/v05/practice"
FIX = ROOT / "tests/checker/practice"
BENCH = runpy.run_path(str(ROOT / "tools/checker_bench.py"))
CORPUS = runpy.run_path(str(ROOT / "tests/v04_protocol/cases.py"))
NAMES = runpy.run_path(str(ROOT / "tests/v04_protocol/protocol.py"))
PROVIDER = runpy.run_path(str(ROOT / "tests/v04_provider/check.py"))
require = BENCH["require"]
materialize = BENCH["materialize"]
describe = BENCH["describe"]
SOURCE = "src/semantics/source/"
LOAD = SOURCE + "load.lite"
ORDER = "src/semantics/resolve/order.lite"
MERGE = "src/semantics/merge/merge.lite"
FROZEN = ROOT / "tests/fixtures/v04/selfhost"
CHECK = "src/semantics/check/"
REPORT = CHECK + "report.lite"
ISSUES = CHECK + "report_order.lite"
BOTH = "DirectoryLister, SourceReader"


def replace(text, old, new, count=1):
    require(text.count(old) == count, f"expected {count} occurrence(s) of {old!r}")
    return text.replace(old, new)


def edit(src, file, old, new):
    src[file] = replace(src[file].decode(), old, new).encode()


def split_provider(original):
    src = original.copy()
    interface = SOURCE + "source.lite"
    edit(src, interface, "interface SourceProvider", "interface DirectoryLister")
    edit(src, interface, "    string? ReadSource", "}\n\npub interface SourceReader {\n    string? ReadSource")
    edit(src, interface, "where P : SourceProvider", "where P : " + BOTH)
    for name in ("Disk", "Memory"):
        edit(src, SOURCE + name.lower() + ".lite", name + " : SourceProvider", name + " : " + BOTH)
    for name, bound in (("Index", "DirectoryLister"), ("Members", "DirectoryLister"),
                        ("Read", "SourceReader"), ("Configuration", "SourceReader"),
                        ("Discover", BOTH), ("Reach", BOTH), ("SnapshotOf", BOTH)):
        header = src[LOAD].decode().split(name + "<borrow P>", 1)[1].split("{", 1)[0]
        edit(src, LOAD, name + "<borrow P>" + header,
             name + "<borrow P>" + replace(header, "SourceProvider", bound))
    return src


def sort_variant(original, mode):
    src = original.copy()
    if mode in ("direct", "object"):
        # Only the two sort implementations come from v0.4. Keep the
        # production merge module available to other consumers (checker).
        for file in (ORDER, SOURCE + "order.lite"):
            src[file] = (FROZEN / file).read_bytes()
        return BENCH["sort_variant"](src, mode) if mode == "object" else src
    for file, buffers in ((ORDER, "mut rows, mut left"), (SOURCE + "order.lite", "mut names, mut scratch")):
        arg, prefix = "(x, y) => Before(x, y)", ""
        if mode in ("capture", "reverse"):
            # Reverse the projection only. Discovery order must stay canonical.
            reverse = mode == "reverse" and file == ORDER
            prefix = f"let reverse = {str(reverse).lower()};\n    "
            arg = "[reverse] (x, y) => { if (reverse) { return Before(y, x); } return Before(x, y); }"
        edit(src, file, f"merge.Sort({buffers}, 0, count, Before);",
             prefix + f"merge.Sort({buffers}, 0, count, {arg});")
    return src


def sink_variant(original):
    src = original.copy()
    text = src[ISSUES].decode()
    first = text.index("void ReportDiagnostics(")
    last = text.index("List<int> ReportContracts(", first)
    body = text[first:last].split('let target = diagnostics.Targets.TryGet(row.Row) ?? "";\n', 1)[1]
    body = body.removesuffix("    }\n}\n\n")
    writer = ("void WriteDiagnostic(World w, ReportDiagnostic item, string target) throws io.OutputError {\n" +
              textwrap.indent(textwrap.dedent(body), "    ") + "}\n\n")
    src[ISSUES] = (text[:first] + writer + (FIX / "sink.lite").read_text(encoding="utf-8")
                   + "\n" + text[last:]).encode()
    edit(src, REPORT, "        ReportDiagnostics(w, issues, diagnostics)?;\n    }",
         "    }\n    let count = ReportDiagnostics(w, issues, diagnostics, countOnly)?;")
    edit(src, REPORT, "bodies, diagnostics.Details.Count)?;", "bodies, count)?;")
    return src


def compile_project(run, name, src, target, *, error=False):
    folder = run["root"] / name
    materialize(folder, src)
    command = [str(run["lite"]), "check" if error else "build", "--project", "lite.toml",
               "--target", target, "--no-gc", "--json"]
    if not error:
        command.append("--test-runtime")
    row = run["builds"][name + "/" + target] = dict(command=command)
    print(name, target, flush=True)
    start = time.perf_counter_ns()
    p = subprocess.run(command, cwd=folder, capture_output=True, timeout=300)
    row.update(elapsed_ns=time.perf_counter_ns() - start, exit=p.returncode)
    (folder / (target + ".json")).write_bytes(p.stdout)
    data = json.loads(p.stdout)
    require(p.returncode == int(error) and data["ok"] == (not error) and not p.stderr,
            f"{name}: {(p.stderr or p.stdout)[:800]!r}")
    if error:
        row.update(diagnostics=data["diagnostics"])
        return data["diagnostics"]
    exe, info = BENCH["inspect_build"](folder, target, True)
    row.update(info, effects=data["effects"], io=data["io"])
    return exe


def negative(run, label, src, target, file, call, token, code, bound=None):
    ds = compile_project(run, label, src, target, error=True)
    text = src[file]
    require(text.count(call) == 1, f"{label} ambiguous test location")
    start = text.index(call) + call.index(token)
    at = dict(file=file, start=start, end=start + len(token))
    if file == LOAD:
        at = dict(file=file, start=text.index(call), end=text.index(call) + len(call))
    require(len(ds) == 1 and ds[0]["code"] == code and ds[0]["primary"] == at,
            f"{label}: expected {code} at {at}, found {ds}")
    if bound:
        d = ds[0]
        related = {r["reason"]: src[r["file"]][r["start"]:r["end"]] for r in d["related"]}
        require(d["expected_type"] == "semantics.source." + bound
                and related["required_bound"] == related["interface_declaration"] == bound.encode(),
                f"{label}: lost bound evidence {d}")
        if file == LOAD:
            require(related["type_argument"] == token and related["callee_declaration"] == call.split(b"(")[0],
                    f"{label}: lost forwarding evidence {d}")


def missing_bounds(run, split):
    for missing, keep, call in (("SourceReader", "DirectoryLister", b"Read(provider, mut state.Session, name, module)"),
                                ("DirectoryLister", "SourceReader", b"Members(provider, mut state, sourceRoot, module)")):
        src = split.copy()
        text = src[LOAD].decode()
        pos = text.index(BOTH, text.index("Discover<borrow P>"))
        src[LOAD] = (text[:pos] + text[pos:].replace(BOTH, keep, 1)).encode()
        negative(run, "no-" + missing, src, "resolver", LOAD, call, b"provider", "E1502", missing)
    src = split.copy()
    file = SOURCE + "memory.lite"
    edit(src, file, "Memory : " + BOTH, "Memory : DirectoryLister")
    src[file] += (b"\nProject Unused(Memory source, List<string> args) throws SourceError { "
                  b"return LoadFrom(source, args)?; }\n")
    negative(run, "implicit", src, "resolver", file, b"LoadFrom(source, args)", b"source", "E1502", "SourceReader")


def inspect_calls(exe, mode):
    rows = json.loads((exe.parent / "instances.json").read_bytes())
    functions = dict(re.findall(r"^define [^\n]*?@F\.([^(]+)\([^\n]*\{\n(.*?)^\}",
                                (exe.parent / "program.ll").read_text(encoding="utf8"), re.M | re.S))

    def called(decl):
        return [i for i in rows if i["called"] and i["declaration"] == "semantics." + decl]

    def direct(instance, callee):
        target, = called(callee)
        require("@F." + target["symbol"] + "(" in functions[instance["symbol"]],
                f"missing direct call to {callee} in {instance}")

    if mode == "sink":
        methods = called("check.Batch.ReportTo")
        require(len(methods) == 2, "expected two ReportTo instances")
        for name, io in (("Counter", []), ("Writer", ["stdout"])):
            method, = [m for m in methods if m["function_type_arguments"] == ["semantics.check." + name]]
            require(method["owner_type_arguments"] == ["semantics.check.ReportDiagnostic"] and method["io"] == io,
                    f"incorrect owner or effects {method}")
            direct(method, "check." + name + ".Report")
        return methods
    if mode == "object":
        sort, = called("resolve.Sort")
        direct(sort, "resolve.ByLocation.Less")
        return [sort]
    if mode in ("function", "lambda", "capture", "reverse"):
        methods = called("merge.Sort")
        require(sorted(m["type_arguments"] for m in methods) == [["semantics.resolve.Order"], ["string"]],
                f"{mode}: incorrect Sort instances")
        for m in methods:
            body = functions[m["symbol"]]
            require(len(re.findall(r"call i1 %[\w.]+\(", body)) == 2, f"{mode}: comparator calls missing")
        return methods
    owner = "Memory" if mode == "memory" else "Disk"
    for caller, callee in (("Index", "ListFiles"), ("Read", "ReadSource"), ("Configuration", "ReadSource")):
        caller_row, = called("source." + caller)
        direct(caller_row, f"source.{owner}.{callee}")
    return called("source." + owner + ".ReadSource") + called("source." + owner + ".ListFiles")


def measure(row, exe, cwd, args, status, closed=False):
    env = dict(os.environ, LITE_TEST_COPIES="1", LITE_TEST_LIST="1")
    row.update(exe=str(exe), cwd=str(cwd), args=args, closed_stdout=closed)
    output = subprocess.PIPE
    if closed:
        reader, output = os.pipe()
        os.close(reader)
    try:
        start = time.perf_counter_ns()
        child = subprocess.Popen([exe, *args], cwd=cwd, env=env, stdin=subprocess.DEVNULL,
                                 stdout=output, stderr=subprocess.PIPE)
    finally:
        if closed:
            os.close(output)
    with child:
        try:
            out, err = child.communicate(timeout=120)
        except subprocess.TimeoutExpired:
            child.kill()
            child.wait()
            raise
        out = out or b""
        row.update(exit=child.returncode, elapsed_ns=time.perf_counter_ns() - start,
                   stdout=describe(out), lines=out.count(b"\n"), stderr=err.decode("utf8", "replace"))
        mem = BENCH["Counters"]()
        mem.cb = ctypes.sizeof(mem)
        require(ctypes.windll.psapi.GetProcessMemoryInfo(
            ctypes.c_void_p(int(child._handle)), ctypes.byref(mem), mem.cb), "missing Windows memory counters")
        row["peak_working_set_bytes"] = mem.peak_working_set
    m = re.search(rb"lite:copy bytes=(\d+)\r?\nlite:list copies=(\d+) retains=(\d+) "
                  rb"releases=(\d+)\r?\nlite:alloc calls=(\d+) live=(\d+)\r?\n\Z", err)
    require(child.returncode == status and m and mem.peak_working_set, f"unexpected result {row}")
    row["probe"] = dict(zip(("text_copied_bytes", "list_copied_elements", "list_retains", "list_releases",
                             "alloc_calls", "live"), map(int, m.groups())))
    require(row["probe"]["live"] == 0, f"leak {row}")
    return out, err[:m.start()]


def compare(run, name, left, right, *, reverse=False):
    if left == right:
        return
    index, (a, b) = next((i, pair) for i, pair in enumerate(zip_longest(
        left.splitlines(keepends=True), right.splitlines(keepends=True)), 1) if pair[0] != pair[1])
    diff = dict(line=index, baseline=a.decode(errors="replace") if a else None,
                variant=b.decode(errors="replace") if b else None)
    if reverse:
        run["reversed"][name] = diff
        return
    run["first_difference"] = dict(case=name, **diff)
    materialize(run["root"], {"baseline.out": left, "variant.out": right})
    raise ValueError(f"{name}: first difference at line {index}")


def providers(run, original):
    split = split_provider(original)
    missing_bounds(run, split)
    probes = PROVIDER["HERE"]
    shared = {p.relative_to(probes).as_posix(): p.read_bytes()
              for name in ("disk", "memory", "probe") for p in (probes / name).glob("*.lite")}
    cwd = run["root"] / "provider-input"
    materialize(cwd, {k: v.encode() for k, v in PROVIDER["FILES"].items()})
    reference = None
    for variant, src in (("direct", original), ("split", split)):
        name = "provider-" + variant
        project = {**src, **{"src/" + k: v for k, v in shared.items()},
                   "lite.toml": (probes / "lite.toml").read_bytes()}
        folder = run["root"] / name
        for target in ("memory", "disk"):
            exe = compile_project(run, name, project, target)
            row = run["builds"][name + "/" + target]
            row["dispatch"] = inspect_calls(exe, target)
            disk = target == "disk"
            require(set(row["effects"]) == ({"env.args", "env.cwd", "fs.list", "fs.read"} if disk else set())
                    and set(row["objects"]) & {"fs.obj", "args.obj"} == ({"fs.obj", "args.obj"} if disk else set()),
                    f"{name} {target}: effects or linked objects")
            args = ["--project", "lite.toml", "--all-targets"] if disk else []
            sample = run["runs"][name + "/" + target] = {}
            out, err = measure(sample, exe, cwd, args, 0)
            require(not err and out, f"unexpected loader output {sample}")
            if reference is None:
                reference = out
            compare(run, name + "/" + target, reference, out)
        # Original handwritten checks include invalid UTF-8, hard links,
        # directory spelling, target selection, and failing manifests.
        PROVIDER["check"](folder / ".lite", folder)
        run["providers"].append(variant)
    return split


def stability(run, src, mode):
    project = {**src, "src/semantics/resolve/stability.lite": (FIX / "stability.lite").read_bytes(),
               "src/cmd/stability/main.lite": b"import semantics.resolve;\n"
                                              b"int Main() { return resolve.CheckOrder(); }\n"}
    project["lite.toml"] += b'\nstability = "cmd.stability"\n'
    name = "stability-" + mode
    exe = compile_project(run, name, project, "stability")
    row = run["runs"][name] = {}
    out, err = measure(row, exe, run["root"], [], 0)
    expected = [1, 4, 5, 8, 0, 2, 7, 3, 6] if mode != "reverse" else [3, 6, 0, 2, 7, 1, 4, 5, 8]
    row["order"] = list(map(int, out.splitlines()))
    require(not err and row["order"] == expected, f"{mode} unstable order {row}")


def merge_slots(run, variants):
    # lite_list_copy does not count builder Add/Set. Instrument a separate
    # binary, using each completed merge's final cursor and scratch length.
    # Never include its print allocations in the cost comparison.
    for mode in ("direct", "object", "function", "capture"):
        src = variants[mode].copy()
        generic = mode in ("function", "capture")
        file = MERGE if generic else ORDER
        edit(src, file, "        at += 1;\n    }\n}",
             '        at += 1;\n    }\n    print($"@merge {left.Count} {at - first}");\n}')
        if not generic:
            edit(src, SOURCE + "order.lite", "        names.Set(start + i, scratch[i]);\n        i += 1;\n    }",
                 '        names.Set(start + i, scratch[i]);\n        i += 1;\n    }\n'
                 '    print($"@merge {scratch.Count} {scratch.Count}");')
        for file, kind in ((ORDER, "Order"), (SOURCE + "order.lite", "string")):
            edit(src, file, "    let count =", f'    print("@{kind}");\n    let count =')
        exe = compile_project(run, "slots-" + mode, src, "resolver")
        for case in ("selfhost-all", "v04-selfhost-all"):
            row = {}
            out, err = measure(row, exe, run["root"] / "names" / case, CORPUS["ALL"], 0)
            output = bytearray()
            counts = {k: dict(merges=0, scratch_add=0, rows_set=0) for k in ("Order", "string")}
            current = None
            for line in out.splitlines(keepends=True):
                if line.startswith(b"@merge "):
                    require(current is not None, "missing merge type marker")
                    _, left, writes = line.split()
                    current["merges"] += 1
                    current["scratch_add"] += int(left)
                    current["rows_set"] += int(writes)
                elif line.startswith(b"@"):
                    current = counts[line.strip()[1:].decode()]
                else:
                    output.extend(line)
            sample = run["runs"]["names/" + case][mode]
            require(not err and describe(output) == sample["stdout"] and all(x["merges"] for x in counts.values()),
                    f"{mode}/{case}: invalid merge probe stream")
            sample["merge_slots"] = counts
            if mode == "object":
                require(counts == run["runs"]["names/" + case]["direct"]["merge_slots"],
                        f"{case}: object changed merge writes")
            if generic:
                require(counts["Order"] == run["runs"]["names/" + case]["direct"]["merge_slots"]["Order"],
                        f"{case}: projection merge writes changed")


def resolvers(run, original, parts):
    variants = {"function": original}
    if "provider" in parts:
        variants["split"] = providers(run, original)
    if "sort" in parts:
        variants.update({mode: sort_variant(original, mode)
                         for mode in ("direct", "object", "lambda", "capture", "reverse")})
        run["frozen_sort"] = {f: describe(variants["direct"][f]) for f in (ORDER, SOURCE + "order.lite")}
    programs = {}
    for mode, src in variants.items():
        exe = programs[mode] = compile_project(run, mode, src, "resolver")
        row = run["builds"][mode + "/resolver"]
        row["dispatch"] = inspect_calls(exe, mode)
        baseline = run["builds"]["function/resolver"]
        require(all(row[k] == baseline[k] for k in ("io", "effects", "objects")), f"{mode} resolver effects")
        if mode == "split":
            require(row["instance_count"] == baseline["instance_count"], "unexpected provider instances")
        if "sort" in parts and mode != "split":
            stability(run, src, mode)
    std = {"std." + p.stem: p.read_bytes() for p in (ROOT / "std").glob("*.lite")}
    for case in CORPUS["cases"](run["root"] / "input/lite.toml"):
        cwd = run["root"] / "names" / case.name
        cwd.mkdir(parents=True)
        materialize(cwd, case.files)
        trials = run["runs"]["names/" + case.name] = {}
        for mode, exe in programs.items():
            row = trials[mode] = {}
            out, err = measure(row, exe, cwd, case.args, case.exit, case.closed_stdout)
            if mode == "function":
                if case.exit == 2:
                    require(not out and err.startswith(b"resolver: "), f"{case.name}: tool error")
                else:
                    require(not err, f"{case.name}: unexpected stderr")
                    rows = NAMES["decode"](out)
                    if case.exact is not None:
                        require(not NAMES["difference"](case.exact, rows), f"{case.name}: hand-written events")
                    NAMES["validate"](case, rows, std)
                    row["summary"] = rows[-1]
                    del rows
                expected, expected_err = out, err
            else:
                compare(run, case.name + "/" + mode + "/stderr", expected_err, err)
                compare(run, case.name + "/" + mode, expected, out, reverse=mode == "reverse")
                if mode == "reverse" and case.exit != 2:
                    require(row["lines"] == trials["function"]["lines"]
                            and out.rsplit(b"\n", 2)[-2] == expected.rsplit(b"\n", 2)[-2],
                            f"{case.name}: reverse changed event counts")
        run["names_cases"] += 1
    if "sort" in parts:
        for name in ("selfhost-all", "v04-selfhost-all"):
            require(name + "/reverse" in run["reversed"], f"{name}: reverse undetected")
        merge_slots(run, variants)


def checker_cases(run):
    yield "selfhost", run["root"] / "input", (*CORPUS["ALL"], "--no-gc"), [], False
    for target in ("lexer", "parser", "resolver", "checker"):
        args = ("--project", "lite.toml", "--target", target, "--no-gc")
        yield "selfhost-" + target, run["root"] / "input", args, [], False
    # Both import the same file. Only a calls Heap and owns the failure.
    cwd = run["root"] / "cases/target"
    materialize(cwd, {
        "lite.toml": b'[project]\nname="demo"\nsource="src"\n[targets]\na="one"\nb="two"\n',
        "src/one/main.lite": b"import lib; int Main() { return lib.Heap(); }",
        "src/two/main.lite": b"import lib; int Main() { return 1; }",
        "src/lib/gc.lite": (b"mutable type Node { mut Shared<Node>? Next; }\n"
                            b"pub int Heap() { let value = shared Node(null); return 42; }\n"),
    })
    yield "target", cwd, (*CORPUS["ALL"], "--no-gc"), [("E0501", 75, 92)], False
    for case, expected in (
        ("box", []),
        ("box_other", [("E0104", 85, 89)]),
        ("batch", []),
        ("batch_let", [("E0201", 615, 620)]),
        ("batch_missing", [("E1702", 634, 639)]),
        ("bound_forward", [("E1502", 125, 135)]),
    ):
        cwd = run["root"] / "cases" / case
        materialize(cwd, {"main.lite": (FIX.parent / "hand" / case / "main.lite").read_bytes()})
        yield case, cwd, ("main.lite",), expected, False
    for count in (8, 512):
        cwd = run["root"] / "cases" / str(count)
        text = ("".join(f"int Bad{i:04}() {{ return true; }}\n" for i in range(count))
                + "int Main() { return 42; }\n")
        materialize(cwd, {"main.lite": text.encode()})
        expected = [("E0104", m.start(), m.end()) for m in re.finditer("true", text)]
        yield str(count), cwd, ("main.lite",), expected[:500], count > 500


def check_merge(row, lines, original):
    """Check source calls separately from instances reachable from each target."""
    events = [json.loads(line) for line in lines if MERGE.encode() in line and line.startswith(
        (b'{"event":"Call"', b'{"event":"Instance"', b'{"event":"CallEdge"'))]
    start = original[MERGE].index(b"Sort<T>")
    sort = dict(file=MERGE, start=start, end=start + 4, kind="function", module="semantics.merge")
    targets = set(row["summary"]["targets"]) & {"checker", "resolver"}
    row["merge"] = []
    sites = [(SOURCE + "order.lite", "string", b"Before", targets, targets),
             (ORDER, "semantics.resolve.Order", b"Before", targets, targets & {"resolver"})]
    if b"merge.Sort(" in original[ISSUES]:
        checker = targets & {"checker"}
        sites.append((ISSUES, "semantics.check.ReportKey", b"ReportLess", checker, checker))
    for file, kind, comparator, visible, reachable in sites:
        calls = [e for e in events if e["event"] == "Call" and e["file"] == file]
        require(len(calls) == int(bool(visible)), f"unexpected Sort calls in {file}: {calls}")
        if not visible:
            continue
        call, = calls
        require(call["valid"] and call["declaration"] == sort and call["type_arguments"] == [kind]
                and call["modes"] == ["mut", "mut", "read", "read", "read"] and set(call["targets"]) == visible,
                f"incorrect Sort signature {call}")
        instances = [e for e in events if e["event"] == "Instance" and e["declaration"] == sort
                     and e["type_arguments"] == [kind]]
        require(sorted(t for e in instances for t in e["targets"]) == sorted(reachable),
                f"{kind} reachability mismatch {instances}")
        pos = original[file].index(comparator + b"(")
        for target in sorted(reachable):
            edges = [e for e in events if e["event"] == "CallEdge" and target in e["targets"]]
            direct, = [e for e in edges if e["kind"] == "direct" and e["file"] == file and e["declaration"] == sort]
            require(direct["arguments"] == [kind] and direct["start"] == call["start"]
                    and direct["end"] == call["end"], f"bad Sort edge {direct}")
            indirect = [e for e in edges if e["kind"] == "indirect" and e["caller"] == sort
                        and e["caller_arguments"] == [kind]]
            require(len({e["start"] for e in indirect}) == len(indirect) == 2 and all(
                e["declaration"]["file"] == file and e["declaration"]["start"] == pos
                and e["declaration"]["end"] == pos + len(comparator) for e in indirect),
                f"wrong callback edges {indirect}")
            row["merge"].append(dict(target=target, call=call, direct=direct, indirect=indirect))


def check_output(row, out, expected, truncated, name, original):
    require(out.endswith(b"\n") and b"\r" not in out, "expected LF checker output")
    lines = out.split(b"\n")[:-1]
    summary = row["summary"] = json.loads(lines[-1])
    require(summary["event"] == "Summary" and summary["version"] == 1 and summary["phase"] == "check"
            and summary["status"] == ("error" if expected else "ok") and summary["truncated"] is truncated
            and summary["errors"] == summary["counts"]["Diagnostic"] == len(expected)
            and sum(summary["counts"].values()) == len(lines) - 1, f"invalid checker Summary {summary}")
    diagnostics = [json.loads(line) for line in lines if line.startswith(b'{"event":"Diagnostic"')]
    observed = [(d["code"], d["start"], d["end"]) for d in diagnostics]
    file, targets = ("src/lib/gc.lite", ["a"]) if name == "target" else ("main.lite", ["main"])
    require(observed == expected and all(d["file"] == file and d["targets"] == targets for d in diagnostics),
            f"diagnostic mismatch: {observed[:8]} vs {expected[:8]}")
    if name.startswith("selfhost"):
        selected = ["checker", "lexer", "parser", "resolver"] if name == "selfhost" else [name.split("-")[1]]
        require(summary["targets"] == selected and summary["blocked"] == 0, f"incomplete check {summary}")
        check_merge(row, lines, original)
    return lines[-1] + b"\n"


def check_projects(run, checker):
    # Check the changes as source too. Keep both diagnostic projections:
    # seed JSON v1 has named related positions, checker emits locations only.
    cases = {"sink": None, "readonly": "checker"}
    if "provider" in run["parts"]:
        cases.update({"split": None, "no-DirectoryLister": "resolver",
                      "no-SourceReader": "resolver", "implicit": "resolver"})
    if "sort" in run["parts"]:
        cases["capture"] = None
    args = [*CORPUS["ALL"], "--no-gc"]
    for name, negative_target in cases.items():
        cwd = run["root"] / name
        row = run["runs"]["project/" + name] = {}
        if negative_target:
            expected, = run["builds"][name + "/" + negative_target]["diagnostics"]
        else:
            seed = subprocess.run([run["lite"], "check", *args, "--json"], cwd=cwd,
                                  capture_output=True, timeout=180)
            row["seed"] = json.loads(seed.stdout)
            require(not seed.returncode and row["seed"]["ok"], f"{name}: all-target check failed")
        out, err = measure(row, checker, cwd, args, int(bool(negative_target)))
        row["summary"] = summary = json.loads(out.rsplit(b"\n", 2)[-2])
        require(not err and summary["status"] == ("error" if negative_target else "ok")
                and summary["errors"] == int(bool(negative_target)) and not summary["truncated"]
                and summary["targets"] == ["checker", "lexer", "parser", "resolver"],
                f"{name}: checker summary {summary}")
        if negative_target:
            issue, = [json.loads(line) for line in out.splitlines() if line.startswith(b'{"event":"Diagnostic"')]
            row["diagnostic"] = issue
            require(issue["code"] == expected["code"]
                    and all(issue[k] == v for k, v in expected["primary"].items()),
                    f"{name}: checker location {issue} differs from seed {expected}")
            for link in expected["related"]:
                if link["reason"] in ("required_bound", "available_bound", "type_argument", "readonly_binding"):
                    require({k: link[k] for k in ("file", "start", "end")} in issue["related"],
                            f"{name}: missing {link} in {issue}")


def sinks(run, original):
    src = sink_variant(original)
    bad = src.copy()
    edit(bad, ISSUES, "var writer = Writer(0);", "let writer = Writer(0);")
    negative(run, "readonly", bad, "checker", ISSUES, b"batch.ReportTo(mut writer, w)", b"writer", "E0201")
    baseline = compile_project(run, "function", original, "checker")
    sink = compile_project(run, "sink", src, "checker")
    row = run["builds"]["sink/checker"]
    row["dispatch"] = inspect_calls(sink, "sink")
    require(all(row[k] == run["builds"]["function/checker"][k] for k in ("io", "effects", "objects")),
            "checker effects changed")
    for name, cwd, args, expected, truncated in checker_cases(run):
        trials = run["runs"]["checker/" + name] = {}
        for mode, exe in (("direct", baseline), ("sink", sink)):
            detail = trials[mode] = {}
            out, err = measure(detail, exe, cwd, args, int(bool(expected)))
            require(not err, f"{name} unexpected stderr {err}")
            if mode == "direct":
                reference = out
            else:
                compare(run, "checker/" + name, reference, out)
            summary = check_output(detail, out, expected, truncated, name, original)
            count = trials[mode + "-count"] = {}
            quiet, err = measure(count, exe, cwd, (*args, "--count-only"), int(bool(expected)))
            require(not err, f"{name} count-only stderr {err}")
            compare(run, name + "/" + mode + "/summary", summary, quiet)
    cwd = run["root"] / "cases/8"
    row = run["runs"]["checker/closed"] = {}
    _, err = measure(row, sink, cwd, ["main.lite"], 2, closed=True)
    require(err.startswith(b"checker: stdout "), f"lost stdout error {err}")
    # A closed pipe can fail before reaching diagnostics. Also inject a
    # failure specifically in Writer.Report, after exactly one success.
    fault = src.copy()
    edit(fault, ISSUES, "        WriteDiagnostic(w, item, target)?;",
         "        if (this.Count == 1) { throw io.OutputError.Stdout(1729); }\n"
         "        WriteDiagnostic(w, item, target)?;")
    exe = compile_project(run, "fault", fault, "checker")
    row = run["runs"]["checker/writer-error"] = {}
    out, err = measure(row, exe, cwd, ["main.lite"], 2)
    require(err.splitlines() == [b"checker: stdout 1729"]
            and out.count(b'{"event":"Diagnostic"') == 1 and b'{"event":"Summary"' not in out,
            f"lost writer error or emitted a false Summary {row}")
    quiet, err = measure(run["runs"].setdefault("checker/counter-only", {}), exe, cwd,
                         ["main.lite", "--count-only"], 1)
    require(not err and describe(quiet) == run["runs"]["checker/8"]["sink-count"]["stdout"],
            "counter called writer or changed summary")
    check_projects(run, sink)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--lite", required=True, type=Path)
    parser.add_argument("--source", type=Path, default=ROOT / "selfhost", help="unmodified selfhost project")
    parser.add_argument("--only", choices=("provider", "sort", "sink"), action="append")
    args = parser.parse_args()
    if not __debug__:
        parser.error("provider tests require Python assertions")
    os.environ.update(CARGO_BUILD_JOBS="2", RUST_TEST_THREADS="2")
    WORK.mkdir(parents=True, exist_ok=True)
    root = Path(tempfile.mkdtemp(prefix="run-", dir=WORK))
    report = root / "result.json"
    parts = args.only or ["provider", "sort", "sink"]
    run = dict(root=root, lite=args.lite.resolve(), source=args.source.resolve(), parts=parts,
               builds={}, runs={}, providers=[],
               reversed={}, names_cases=0, ok=False)
    print(report, flush=True)
    try:
        run["compiler"] = BENCH["fingerprint"](run["lite"])
        run["harness"] = {p.name: BENCH["fingerprint"](p) for p in (Path(__file__), *sorted(FIX.glob("*.lite")))}
        original = BENCH["project"](args.source.resolve())
        run["inputs"] = BENCH["inventory"](original)
        materialize(root / "input", original)
        if "sort" in parts or "provider" in parts:
            resolvers(run, original, parts)
        if "sink" in parts:
            sinks(run, original)
        require(run["compiler"] == BENCH["fingerprint"](run["lite"]), "compiler changed during experiment")
        run["ok"] = True
    except Exception as exc:
        run["error"] = str(exc)
        raise
    finally:
        report.write_text(json.dumps(run, ensure_ascii=False, default=str, indent=2) + "\n", encoding="utf-8")
    print(f"passed {parts}, names cases {run['names_cases']}, reverse differences {len(run['reversed'])}")


if __name__ == "__main__":
    main()
