"""Windows x64 source-to-executable oracle. See tests/v06/oracle/README.md."""
import argparse
from collections import Counter
from contextlib import ExitStack
from dataclasses import asdict, replace
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile
import time

sys.dont_write_bytecode = True
sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "tests/v06/oracle"))
import oracle_cases as suite


class Mismatch(Exception):
    pass


class BuildStopped(Exception):
    def __init__(self, status, message):
        self.status = status
        super().__init__(message)


def require(condition, message):
    if not condition:
        raise Mismatch(message)


def digest(data):
    return hashlib.sha256(data).hexdigest()


def dump(value):
    return json.dumps(value, sort_keys=True, ensure_ascii=True, allow_nan=False)


def write(path, value):
    path.write_bytes((dump(value) + "\n").encode())


def parse(data):
    def unique(pairs):
        obj = dict(pairs)
        require(len(obj) == len(pairs), "duplicate JSON key")
        return obj

    def invalid(token):
        raise Mismatch("invalid JSON constant " + token)

    try:
        return json.loads(data.decode("utf8"), object_pairs_hook=unique, parse_constant=invalid)
    except ValueError as exc:
        raise Mismatch(f"invalid JSON: {exc}") from exc


def compare(label, expected, actual):
    if expected == actual:
        return
    pos = next((i for i, (x, y) in enumerate(zip(expected, actual)) if x != y),
               min(len(expected), len(actual)))
    raise Mismatch(f"{label} byte {pos}: expected {expected[pos:pos+48]!r} ({len(expected)} bytes), "
                   f"got {actual[pos:pos+48]!r} ({len(actual)} bytes)")


def held_out(path, cases):
    """A separate, trusted mutation file is revealed after implementation."""
    by_name = {c.name: c for c in cases}
    rows = parse(path.read_bytes())
    require(isinstance(rows, list) and rows, "empty holdout")
    for i, row in enumerate(rows):
        base = by_name[row["base"]]
        files = base.sources.copy()
        key = row.get("file", "main.lite")
        require(row["old"] != row["new"], "no-op holdout")
        files[key] = suite.change(files[key], row["old"], row["new"])
        test = replace(base.runs[0], code=row["code"], out=row["out"], stdin=row.get("stdin", "").encode(),
                       args=tuple(row.get("args", ())), path=row.get("path", ""),
                       files={n: bytes.fromhex(v) for n, v in row.get("files", {}).items()},
                       lists=tuple(row["lists"]) if "lists" in row else base.runs[0].lists)
        yield replace(base, name=f"held-{i:02}-{base.name}", sources=files, runs=(test,))


def validate(cases):
    names = [c.name for c in cases]
    require(names and len(set(names)) == len(names), "empty corpus or duplicate case")
    for c in cases:
        require(bool(c.runs) != bool(c.reject), f"{c.name}: specify either executions or rejection")
        for name, raw in c.sources.items():
            require(not Path(name).anchor and ".." not in Path(name).parts and raw, f"invalid source {name}")
        if c.reject:
            data = c.sources[c.reject.file]
            for a, b in (c.reject.primary, *c.reject.related):
                require(0 <= a < b <= len(data), f"span outside source in {c.name}")
                data[a:b].decode("utf8")
        for r in c.runs:
            require(type(r.code) is int and all(Path(n).name == n for n in r.files), c.name)
            require(not r.closed or (r.code == 2 and r.err and not r.out), c.name)


# Probe counters are decimal uint64_t. The Win64 CRT emits CRLF to stderr.
NUMBER = rb"(0|[1-9][0-9]{0,19})"
REPORT = re.compile(rb"lite:copy bytes=" + NUMBER + rb"\r\nlite:list copies=" + NUMBER +
                    rb" retains=" + NUMBER + rb" releases=" + NUMBER +
                    rb"\r\nlite:alloc calls=" + NUMBER + rb" live=0\r\n")


def check_probe(run, raw):
    prefix = b"".join(f"lite:gc live={n}\r\n".encode() for n in run.gc)
    compare("GC sequence", prefix, raw[:len(prefix)])
    match = REPORT.fullmatch(raw[len(prefix):])
    require(match, f"malformed or incomplete probe or nonzero live: {raw[:240]!r}")
    numbers = tuple(map(int, match.groups()))
    require(max(numbers) < 2**64, "counter overflow")
    copied, copies, retains, releases, calls = numbers
    if run.copy_bytes is not None:
        require(run.copy_bytes == copied, f"text copy expected {run.copy_bytes}, got {copied}")
    if run.lists is not None:
        require(run.lists == numbers[1:4], f"list probe expected {run.lists}, got {numbers[1:4]}")
    require(calls >= run.min_alloc and releases >= retains, f"inconsistent resource totals {numbers}")
    require(calls or not (copies or retains or releases or run.gc), "resources without allocation")
    return dict(bytes=copied, copies=copies, retains=retains, releases=releases, calls=calls, live=0,
                gc=run.gc)


def check_run(run, code, out, err, files, probe, child=False):
    expected = run.out.encode()
    if child and probe:
        # The child is the same instrumented program, with an empty environment.
        # Its CRT report is observable in the parent's byte-by-byte echo.
        raw = bytes(int(n) for n in re.findall(rb"^err ([0-9]{1,3})$", out, re.M))
        require(re.fullmatch(rb"err\nlite:alloc calls=[1-9][0-9]{0,18} live=0\r\n", raw),
                "bad child stderr or child resource leak")
        expected = suite.echo_output(raw).encode()
    compare("stdout", expected, out)
    prefix = run.err.encode()
    compare("stderr", prefix, err[:len(prefix)] if probe else err)
    stats = check_probe(run, err[len(prefix):]) if probe else None
    require(run.code == code, f"exit expected {run.code}, got {code}")
    require(files.keys() == run.files.keys(), f"files expected {list(run.files)}, got {list(files)}")
    for name, data in run.files.items():
        compare(name, data, files[name])
    return stats


def check_diagnostic(expected, errors):
    require(isinstance(errors, list) and len(errors) == 1, "expected exactly one error")
    error = errors[0]
    require(error["code"] == expected.code and error.get("severity", "error") == "error",
            f"expected {expected.code}, got {error.get('code')}")
    require(isinstance(error.get("message"), str) and error["message"].strip(), "missing reason")

    def span(obj):
        a, b = obj["start"], obj["end"]
        require(type(a) is int and type(b) is int and 0 <= a < b, "invalid diagnostic offset")
        return obj["file"].replace("\\", "/"), a, b

    primary = span(error["primary"])
    require(primary == (expected.file, *expected.primary), f"expected {expected.primary}, got {primary}")
    related = [span(item) for item in error.get("related", [])]
    require(len(related) == len(set(related)), "duplicate related evidence")
    for item in expected.related:
        require((expected.file, *item) in related, f"missing related span {item}: {related}")
    for fix in error.get("fixes", []):
        require(not fix.get("edits"), "unsafe automatic source change")


def check_instances(wanted, entries):
    require(isinstance(entries, list) and entries, "missing instance list")

    def args(values):
        return "<" + ",".join(values) + ">" if values else ""

    names, symbols = [], []
    for item in entries:
        owner, dot, name = item["declaration"].rpartition(".")
        key = owner + args(item["owner_type_arguments"]) + dot + name + args(item["function_type_arguments"])
        names.append(key)
        symbols.append(item["symbol"])
    require(len(set(symbols)) == len(symbols) and all(symbols), "duplicated or empty instance symbol")
    for key in wanted:
        require(names.count(key) == 1, f"expected one {key}, got {names.count(key)}")


def check_native(c, manifest, args):
    require(manifest["version"] == 2 and manifest["backend"] == "selfhost"
            and manifest["abi"] == "lite-win64-6", "wrong instance manifest")
    info = manifest["mir"]
    require(info["verified"] is True and info["optimize"] is (args.mir_opt == "on"),
            "missing MIR verification or wrong optimization")
    entries = manifest["instances"]
    nodes = {}
    for row in entries:
        idx = row["id"]
        require(type(idx) is int and idx >= 0 and idx not in nodes, "invalid or duplicate instance id")
        nodes[idx] = row["name"], tuple(row["owner_arguments"]), tuple(row["type_arguments"])
    require(("Main", (), ()) in nodes.values(), "missing entry")
    for edge in manifest["edges"]:
        require(edge["from"] in nodes and edge["to"] in nodes, "dangling instance edge")
    if not c.instances:
        return
    # For the selected fixtures, declaration byte ranges disambiguate
    # equally named methods in the native instance manifest.
    labels = {}
    for item in entries:
        idx = item["id"]
        name, owner, params = nodes[idx]
        site = item["source"]
        if c.name == "method":
            name = {(173, 235): "Store<int>.Read", (109, 137): "Low.Get",
                    (55, 83): "High.Get"}.get((site["start"], site["end"]), name)
            require(owner == (("int",) if name == "Store<int>.Read" else ()), "wrong owner arguments")
        else:
            require(not owner, "unexpected owner arguments")
        labels[idx] = name + ("<" + ",".join(params) + ">" if params else "")
    for key in c.instances:
        require(list(labels.values()).count(key) == 1, f"expected one {key}")
    if c.name == "address":
        addressed = Counter((labels[e["from"]], labels[e["to"]]) for e in manifest["edges"]
                            if e["kind"] == "address")
        require(addressed == Counter([("Main", "<lambda>"), ("Choose", "Inc"),
                                      ("Choose", "Identity<int>")]), f"wrong function addresses: {addressed}")
        return
    source = c.sources["main.lite"]
    calls, dispatch = [], []
    for edge in manifest["edges"]:
        caller, callee = labels[edge["from"]], labels[edge["to"]]
        if caller == "Main":
            at = edge["at"]
            require(edge["kind"] == "direct", "expected direct call")
            calls.append((at["start"], at["end"], callee))
        if edge["kind"] == "dispatch":
            dispatch.append((caller, callee))
    direct = {
        "first": [(61, 73, "First<int>"), (87, 104, "First<int>"), (121, 139, "First<string>"),
                  (154, 175, "First<List<int>>")],
        "method": [(290, 312, "Store<int>.Read<Low>"), (345, 362, "Store<int>.Read<Low>"),
                   (365, 383, "Store<int>.Read<High>")],
    }
    if "Add" in c.instances:
        direct[c.name] = [(source.index(b"Add(", 40), source.index(b");", 40) + 1, "Add")]
    if c.name == "method":
        targets = [(f"Store<int>.Read<{t}>", f"{t}.Get") for t in ("Low", "High")]
        require(Counter(dispatch) == Counter(targets), f"wrong dispatch: {dispatch}")
    require(Counter(calls) == Counter(direct[c.name]), f"unexpected direct call sites: {calls}")


def inside(root, raw, legacy=False):
    path = Path(raw)
    require(legacy or path.is_absolute(), "v2 requires absolute artifact paths")
    result = (root / path).resolve()
    # Rust canonicalize may use Win32 extended paths; pathlib preserves that
    # spelling only on one side. Compare resolved objects under the same root.
    if os.name == "nt" and result.drive.startswith("\\\\?\\"):
        expanded = str(result)[4:]
        normal = Path("\\\\" + expanded[4:] if expanded.startswith("UNC\\") else expanded)
        require(normal.is_absolute() and normal.samefile(result), "inconsistent Win32 path")
        result = normal.resolve()
    require(result.is_relative_to(root) and result.is_file() and result.stat().st_size,
            f"empty, missing or external artifact: {raw}")
    return result


def check_build(c, role, legacy, work, code, out, err, args=None):
    obj = parse(out)
    require(isinstance(obj, dict), "expected one build object")
    if obj.get("status") in ("unsupported", "timeout", "unstable"):
        raise BuildStopped(obj["status"], obj.get("message", obj["status"]))
    if str(obj.get("message", "")).startswith("unsupported"):
        raise BuildStopped("unsupported", obj["message"])
    compare("build stderr", b"", err)
    version = 1 if legacy else 2
    require(type(obj.get("version")) is int and obj["version"] == version, "wrong build version")
    require(legacy or obj.get("backend") == role, "backend mismatch")
    if not legacy:
        status = "source_error" if c.reject else ("built" if role == "seed" else "passed")
        require(obj.get("status") == status, f"expected {status}, got {obj.get('status')}: {str(obj.get('diagnostics'))[:300]}")
    require(obj.get("truncated", False) is False, "incomplete build diagnostics")
    require(obj.get("ok") is (not c.reject), f"unexpected build result: {str(obj.get('diagnostics'))[:360]}")
    if c.reject:
        require(code == 1, f"expected source rejection, got {code}")
        require(not obj.get("phases") and not obj.get("generation"), "build phases after source error")
        require(not obj.get("output") and not obj.get("artifacts") and
                obj.get("publication", "not_published") == "not_published", "published rejected source")
        extras = [str(p.relative_to(work)) for p in work.rglob("*")
                  if p.is_file() and p.relative_to(work).as_posix() not in c.sources]
        require(not extras, f"bad input produced files {extras[:4]}")
        check_diagnostic(c.reject, obj["diagnostics"])
        return None
    require(code == 0 and obj.get("diagnostics") == [], f"build exit {code} or unexpected diagnostics")
    exe = inside(work, obj["output"], legacy)
    require(exe.suffix.lower() == ".exe" and exe.read_bytes()[:2] == b"MZ", "invalid executable")
    if legacy:
        folder = work / ".lite" / (c.target or "main")
        mapping = folder / "program.map"
        entries = obj.get("instances")
    else:
        require(obj.get("publication") == "published", "unpublished executable")
        config = obj["config" if role == "selfhost" else "configuration"]
        require(config["test_runtime"] is args.probe and config["no_gc"] is (not any(r.gc for r in c.runs))
                and config["profile"] == ("release" if args.profile == "size" else args.profile)
                and config["optimize"] == {"dev": "fast-build", "release": "speed", "size": "size"}[args.profile],
                "incorrect configuration")
        require(obj.get("cache") == "disabled" if role == "selfhost" else obj["cache"]["enabled"] is False,
                "cache not disabled")
        artifacts = obj["artifacts"]
        require(inside(work, artifacts["exe"]) == exe, "different reported executable")
        mapping = inside(work, artifacts["map"])
        entries = parse(inside(work, artifacts["instances"]).read_bytes())
        if role == "selfhost":
            for key in ("exe", "object", "ir", "map", "instances"):
                require(digest(inside(work, artifacts[key]).read_bytes()) == obj["sha256"][key],
                        f"mismatched {key} identity")
            check_native(c, entries, args)
    if c.instances and role == "seed":
        check_instances(c.instances, entries)
    text = mapping.read_bytes()
    require(b"main" in text and b".text" in text, "incomplete link map")
    linked = bool(re.search(rb"\blite_gc_(?:alloc|push|pop|collect)\b|\bgc\.obj\b", text))
    require(linked == any(r.gc for r in c.runs), "wrong tracking library in map")
    return exe


def execute(cmd, cwd, evidence, timeout, run=None, probe=False):
    evidence.mkdir()
    raw = evidence / "stdin"
    raw.write_bytes(run.stdin if run else b"")
    env = os.environ.copy()
    flags = {"LITE_TEST_LIST": "1", "LITE_TEST_COPIES": "1"} if probe else {}
    for name in ("LITE_TEST_LIST", "LITE_TEST_COPIES"):
        env.pop(name, None)
    env.update(flags)
    closed = bool(run and run.closed)
    record = dict(command=list(map(str, cmd)), cwd=str(cwd), closed=closed,
                  timeout=timeout, probe=flags, exit=None)
    write(evidence / "command.json", record)
    start = time.monotonic()
    paths = [evidence / name for name in ("stdout", "stderr")]
    with ExitStack() as stack:
        inp = stack.enter_context(raw.open("rb"))
        out, err = (stack.enter_context(p.open("wb")) for p in paths)
        if closed:
            read_fd, write_fd = os.pipe()
            os.close(read_fd)
            out = stack.enter_context(os.fdopen(write_fd, "wb"))
        with subprocess.Popen(cmd, cwd=cwd, stdin=inp, stdout=out, stderr=err, env=env) as child:
            try:
                while child.poll() is None:
                    if time.monotonic() - start > timeout:
                        raise TimeoutError(f"timeout after {timeout}s")
                    if any(p.stat().st_size > 8 * 1024**2 for p in paths):
                        raise Mismatch("stream exceeds limit")
                    time.sleep(0.02)
            finally:
                if child.poll() is None:
                    child.kill()
                record.update(exit=child.wait(), elapsed_ms=round((time.monotonic() - start) * 1000))
                write(evidence / "command.json", record)
    require(all(p.stat().st_size <= 8 * 1024**2 for p in paths), "stream exceeds limit")
    return record["exit"], paths[0].read_bytes(), paths[1].read_bytes()


def command(c, role, exe, args):
    cmd = [exe, "build"]
    cmd.extend(["--project", "lite.toml", "--target", c.target] if c.target else ["main.lite"])
    if not any(r.gc for r in c.runs):
        cmd.append("--no-gc")
    if args.probe:
        cmd.append("--test-runtime")
    cmd.append("--json")
    if not args.legacy:
        cmd.extend(["--json-version", "2", "--no-cache", "--profile",
                    "release" if args.profile == "size" else args.profile])
        if args.profile == "size":
            cmd.extend(["--optimize", "size"])
        if role == "selfhost":
            cmd.extend(["--mir-opt", args.mir_opt])
    return cmd


def expected(c):
    return dict(name=c.name, group=c.group, target=c.target, instances=c.instances,
                sources={k: digest(v) for k, v in c.sources.items()},
                reject=asdict(c.reject) if c.reject else None,
                runs=[dict(asdict(r), stdin=r.stdin.hex(), files={k: v.hex() for k, v in r.files.items()})
                      for r in c.runs])


def observe(c, role, compiler, args, root):
    folder = root / c.name / role
    work = folder / "build"
    work.mkdir(parents=True)
    result = dict(name=c.name, backend=role, status="failed", stage="input", runs=[])
    try:
        for name, data in c.sources.items():
            source = work / name
            source.parent.mkdir(exist_ok=True, parents=True)
            source.write_bytes(data)
        result["stage"] = "build"
        cmd = command(c, role, compiler, args)
        raw = execute(cmd, work, folder / "compiler", args.timeout)
        result["build_exit"] = raw[0]
        for name, data in c.sources.items():
            compare(name, data, (work / name).read_bytes())
        exe = check_build(c, role, args.legacy, work, *raw, args=args)
        if exe:
            result.update(stage="built", exe_sha256=digest(exe.read_bytes()))
        for i, run in enumerate(c.runs):
            result["stage"] = f"run-{i}"
            cwd = folder / f"cwd-{i}"
            cwd.mkdir()
            code, out, err = execute([exe, *run.args], cwd, folder / f"run-{i}", 15, run, args.probe)
            entry = dict(index=i, exit=code, stdout=digest(out), stderr=digest(err))
            result["runs"].append(entry)
            files = {}
            for p in cwd.iterdir():
                require(p.is_file() and not p.is_symlink() and p.stat().st_size <= 1048576,
                        f"unexpected directory, link or large file: {p.name}")
                files[p.name] = p.read_bytes()
            entry["files"] = {n: digest(v) for n, v in files.items()}
            entry["probe"] = check_run(run, code, out, err, files, args.probe, c.name == "process")
            entry["matched"] = True
        result.update(stage="rejected" if c.reject else "executed", status="passed")
    except (OSError, ValueError, KeyError, TypeError, AttributeError, Mismatch, BuildStopped) as exc:
        if isinstance(exc, TimeoutError):
            result["status"] = "timeout"
        elif isinstance(exc, BuildStopped):
            result["status"] = exc.status
        elif isinstance(exc, OSError) or result.get("build_exit") == 2:
            result["status"] = "incomplete"
        result["difference"] = str(exc)[:600]
    write(folder / "result.json", result)
    return result


def tally(cases, roles, results, probe=False):
    plan = [(c.name, role) for c in cases for role in roles]
    require(plan and [(r["name"], r["backend"]) for r in results] == plan,
            "missing, duplicated or out-of-order build result")
    table = {c.name: c for c in cases}
    problems = []
    for item in results:
        c = table[item["name"]]
        if item["status"] != "passed":
            problems.append({k: v for k, v in item.items() if k not in ("runs", "exe_sha256")})
            continue
        require(item["build_exit"] == int(bool(c.reject)) and
                item["stage"] == ("rejected" if c.reject else "executed"), "forged build result")
        require(len(c.runs) == len(item["runs"]), "missing or duplicate execution")
        for i, (run, row) in enumerate(zip(c.runs, item["runs"])):
            require(row["index"] == i and row.get("matched") is True and row["exit"] == run.code,
                    "inconsistent execution")
            require(row.get("files") == {name: digest(data) for name, data in run.files.items()},
                    "inconsistent file summary")
            if not (probe and c.name == "process"):
                require(row.get("stdout") == digest(run.out.encode()), "inconsistent stdout summary")
            if probe:
                require(row.get("probe") and row["probe"]["live"] == 0
                        and tuple(row["probe"]["gc"]) == run.gc, "inconsistent resource summary")
            else:
                require(row.get("stderr") == digest(run.err.encode()) and row.get("probe") is None,
                        "inconsistent stderr summary")
    status = "passed"
    if problems:
        status = "failed"
        if len(roles) > 1:
            for i in range(0, len(results), len(roles)):
                pair = results[i:i + len(roles)]
                if len({(r["status"], r.get("difference")) for r in pair}) > 1:
                    status = "diverged"
                    break
        for reason in ("unsupported", "timeout", "incomplete", "unstable"):
            if any(row["status"] == reason for row in problems):
                status = reason
    return dict(status=status, builds=len(results), matched=len(results)-len(problems),
                runs=sum(len(r["runs"]) for r in results), problems=problems)


def exit_code(status):
    if status == "passed":
        return 0
    return 1 if status in ("failed", "diverged") else 2


def main():
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("--lite", type=Path)
    ap.add_argument("--native", type=Path)
    ap.add_argument("--work", type=Path, default=suite.ROOT / "target/v06/oracle")
    ap.add_argument("--case", action="append", help="group or individual name (repeatable)")
    ap.add_argument("--probe", action="store_true")
    ap.add_argument("--legacy", action="store_true", help="historical v1 seed only")
    ap.add_argument("--profile", choices=["dev", "release", "size"])
    ap.add_argument("--mir-opt", choices=["off", "on"], default="on")
    ap.add_argument("--holdout", type=Path, help="include sealed mutations at evaluation time")
    ap.add_argument("--self-test", action="store_true")
    ap.add_argument("--timeout", type=int, default=180, help="build timeout in seconds")
    args = ap.parse_args()
    if args.timeout <= 0 or (args.legacy and (args.native or args.profile)):
        ap.error("legacy requires a v1 seed without profile; timeout must be positive")
    cases = list(suite.corpus())
    if args.holdout:
        cases.extend(list(held_out(args.holdout, cases)))
    validate(cases)
    if args.case:
        unknown = set(args.case) - {s for c in cases for s in (c.group, c.name)}
        if unknown:
            ap.error(f"unknown case {sorted(unknown)}")
        cases = [c for c in cases if c.group in args.case or c.name in args.case]
    compilers = {n: p.resolve(strict=True) for n, p in (("seed", args.lite), ("selfhost", args.native)) if p}
    summary = dict(version=2, cases=len(cases), rejections=sum(bool(c.reject) for c in cases),
                   inputs=sum(len(c.runs) for c in cases), groups=Counter(c.group for c in cases),
                   corpus_sha256=digest(dump([expected(c) for c in cases]).encode()))
    if not compilers:
        return dict(summary, mode="self-test", status="passed", injections=self_test())
    if args.self_test:
        ap.error("do not mix --self-test and compiler paths")
    if len(compilers) == 2:
        require(digest(compilers["seed"].read_bytes()) != digest(compilers["selfhost"].read_bytes()),
                "identical compiler binaries are not independent")
    args.work.mkdir(parents=True, exist_ok=True)
    root = Path(tempfile.mkdtemp(prefix="oracle-", dir=args.work)).resolve()
    args.profile = args.profile or ("legacy" if args.legacy else "dev")
    summary.update(mode="differential" if len(compilers) == 2 else "single", evidence=str(root),
                   compilers={role: dict(path=str(p), sha256=digest(p.read_bytes()))
                              for role, p in compilers.items()},
                   profile=args.profile, probe=args.probe, mir_opt=args.mir_opt if args.native else None)
    write(root / "plan.json", dict(summary, command=[sys.executable, "-I", *sys.argv]))
    results = []
    for c in cases:
        (root / c.name).mkdir()
        write(root / c.name / "expected.json", expected(c))
        for role, exe in compilers.items():
            results.append(observe(c, role, exe, args, root))
    summary.update(tally(cases, compilers, results, args.probe))
    for role, exe in compilers.items():
        if digest(exe.read_bytes()) != summary["compilers"][role]["sha256"]:
            summary.update(status="unstable", changed=role)
    write(root / "summary.json", summary)
    return summary


def check_models(cases):
    # Independent finite evaluation, not a parser or an interpreter for generated code.
    for name, inclusive in (("boundary", False), ("inclusive", True)):
        for run in cases[name].runs:
            n = len(run.args)
            if n == 0 and not inclusive:
                result = 0, b"ok 0\n"
            else:
                call = f"visit {n}\n".encode()
                result = (13, call + b"bad\n") if n == 1 else (42, call + b"ok 42\n")
            check_run(run, *result, b"", {}, False)
    for name, eager in (("find", False), ("swapped", True)):
        events = []
        selected = []
        for limit in (3, 5):
            events.append("data")
            value = 9
            for n in (0, 1, 4, -1, 7):
                if n < 0:
                    break
                if n == 0:
                    continue
                if eager or n >= limit:
                    events.append(f"test {n}")
                if n >= limit:
                    value = n
                    break
            selected.append(value)
        check_run(cases[name].runs[0], selected[0] * 10 + selected[1],
                  ("\n".join(events) + "\n").encode(), b"", {}, False)


def self_test():
    """Mutation tests exercise the actual decision functions, never invoke a compiler."""
    cases = {c.name: c for c in suite.corpus()}
    check_models(cases)
    tests = []

    def reject(label, operation, *args):
        try:
            operation(*args)
        except Mismatch:
            tests.append(label)
        else:
            raise Mismatch(f"accepted injected fault: {label}")

    require(len(cases["boundary"].sources["main.lite"]) == 591, "boundary sample drift")
    run = cases["boundary"].runs[2]
    raw = run.out.encode()
    check_run(run, 42, raw, b"", {}, False)
    for name, bad in (("missing", b"ok 42\n"), ("duplicate", b"visit 2\n" + raw),
                      ("reordered", b"ok 42\nvisit 2\n"), ("extra", raw + b"\0"),
                      ("newline", raw.replace(b"\n", b"\r\n")), ("wrong-stream", b"")):
        reject(name, check_run, run, 42, bad, raw if name == "wrong-stream" else b"", {}, False)
    reject("stderr", check_run, run, 42, raw, b"warning\n", {}, False)
    reject("wrong-exit", check_run, run, 0, raw, b"", {}, False)
    reject("file", check_run, run, 42, raw, b"", {"stale": b"x"}, False)
    lexer = cases["lexer"].runs[2]
    events = lexer.out.encode().splitlines(keepends=True)
    for name, rows in (("event-loss", events[:-1]), ("event-dup", events + events[-1:]),
                       ("event-order", events[:1] + events[2:3] + events[1:2] + events[3:])):
        reject(name, check_run, lexer, 0, b"".join(rows), b"", {}, False)
    reject("both-wrong", check_run, cases["boundary"].runs[0], 42, b"visit 0\nok 42\n", b"", {}, False)
    item = cases["list"].runs[0]
    probe = b"lite:copy bytes=0\r\nlite:list copies=0 retains=0 releases=1\r\nlite:alloc calls=2 live=0\r\n"
    check_probe(item, probe)
    for label, change in (("leak", probe[:-3] + b"1\r\n"), ("missing-list", probe[64:]),
                          ("duplicate-stats", probe * 2), ("fake-stats", probe.replace(b"calls=2", b"calls=0")),
                          ("double-drop", probe.replace(b"releases=1", b"releases=2")),
                          ("overflow", probe.replace(b"calls=2", b"calls=18446744073709551616"))):
        reject(label, check_probe, item, change)
    reject("missing-root", check_probe, cases["nested"].runs[0], b"lite:gc live=0\r\n" + probe)
    reject("duplicate-key", parse, b'{"ok":false,"ok":true}')
    bad = cases["boundary-moved"]
    diag = dict(code="E0205", message="moved", primary=dict(file="main.lite", start=390, end=391),
                related=[dict(file="main.lite", start=334, end=335)])
    check_diagnostic(bad.reject, [diag])
    reject("missing-reason", check_diagnostic, bad.reject, [dict(diag, related=[])])
    reject("wrong-span", check_diagnostic, bad.reject,
           [dict(diag, primary=dict(file="main.lite", start=390, end=397))])
    reject("duplicate-diagnostic", check_diagnostic, bad.reject, [diag, diag])
    sample = dict(name="boundary", backend="seed", status="passed", build_exit=0, stage="executed", runs=[])
    reject("forged-pass", tally, [cases["boundary"]], ["seed"], [sample])
    reject("forged-count", tally, [cases["boundary"]], ["seed"], [sample, sample])
    reject("missing-side", tally, [cases["boundary"]], ["seed", "selfhost"], [sample])
    reject("wrong-backend", check_build, cases["add"], "selfhost", False, Path("."), 0,
           b'{"version":2,"backend":"seed","ok":true}', b"")
    forged = dict(sample, name="add", runs=[dict(index=0, matched=True, exit=42, files={},
                                                stdout=digest(b"visit 0\n"), stderr=digest(b""))])
    reject("wrong-digest", tally, [cases["add"]], ["seed"], [forged])
    reject("missing-probe", tally, [cases["add"]], ["seed"],
           [dict(forged, runs=[dict(forged["runs"][0], stdout=digest(b""))])], True)
    reject("wrong-file", check_run, cases["binary"].runs[0], 42, cases["binary"].runs[0].out.encode(),
           b"", {"证据.bin": b"!\0\xff"}, False)
    reject("wrong-counter", check_probe, cases["snapshot"].runs[0], probe)
    reject("bad-write-error", check_run, cases["lexer"].runs[-1], 2, b"", b"stdin 232\n", {}, False)
    return tests


if __name__ == "__main__":
    try:
        report = main()
    except (OSError, ValueError, KeyError, TypeError, Mismatch) as exc:
        report = dict(version=2, status="incomplete", error=str(exc))
    print(dump(report))
    sys.exit(exit_code(report["status"]))
