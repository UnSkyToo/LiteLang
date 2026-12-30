"""Run fix/impact against disposable sources. Each invocation keeps both raw streams."""

import argparse
import copy
import hashlib
import json
import os
import subprocess
from pathlib import Path


ROOT = Path(__file__).resolve().parents[3]
CASES = ROOT / "tests/v07/actions/cases.jsonl"


def save(path, obj):
    path.write_text(json.dumps(obj, ensure_ascii=False, indent=2), encoding="utf8")


def require(condition, reason):
    if not condition:
        raise ValueError(reason)


class Replay:
    def __init__(self, tool, out):
        self.exe = tool.resolve()
        self.out = out.resolve()
        self.out.mkdir(parents=True)
        self.count = 0
        self.failures = []
        save(self.out / "tool.json", {"exe": str(self.exe), "sha256": hashlib.sha256(self.exe.read_bytes()).hexdigest()})

    def run(self, status, *args):
        self.count += 1
        stem = self.work / f"{self.count:04}"
        cmd = [str(self.exe), *args, "--json"]
        save(stem.with_suffix(".argv"), cmd)
        p = subprocess.run(cmd, cwd=self.work, timeout=90, capture_output=True)
        stem.with_suffix(".stdout").write_bytes(p.stdout)
        stem.with_suffix(".stderr").write_bytes(p.stderr)
        save(stem.with_suffix(".exit"), p.returncode)
        require(p.returncode == status and not p.stderr, f"{stem.name} expected {status}, received {p.returncode}")
        if "--max-bytes" in args and status != 2:
            require(len(p.stdout) <= int(args[args.index("--max-bytes")+1]), "page larger than budget")
        return json.loads(p.stdout)

    def case(self, name, fn, *args):
        self.work = self.out / name
        self.work.mkdir()
        self.main = self.work / "main.lite"
        try:
            fn(self, *args)
        except (ValueError, OSError, KeyError, TypeError, IndexError, subprocess.TimeoutExpired) as exc:
            failure = f"{name} {exc}"
            if not self.failures:
                save(self.out / "first-difference.json", failure)
            self.failures.append(failure)
            print(failure)


def fix(t, data):
    raw = data["text"].encode()
    t.main.write_bytes(raw)
    plan = t.run(1, "fix", "main.lite")
    require(not plan["applied"] and len(plan["groups"]) == data["groups"], "wrong preview groups")
    require(t.main.read_bytes() == raw, "preview touched source")
    for g in plan["groups"]:
        advice = plan["diagnostics"][g["diagnostic"]-1]["fixes"]
        require(any(f["applicability"] == "automatic" and f["edits"] == g["edits"] for f in advice), "wrong diagnostic")
    t.run(2, "fix", "main.lite", "--apply", "--json-version", "2", "--max-bytes", "1")
    require(t.main.read_bytes() == raw, "paged apply wrote source")
    status = int(not data["groups"] or data.get("remaining", False))
    applied = t.run(status, "fix", "main.lite", "--apply", "--json-version", "2")["result"]
    require(applied["applied"] == bool(data["groups"]), "wrong apply state")
    require(t.main.read_bytes() == data.get("fixed", data["text"]).encode(), "wrong final bytes")
    stamp = t.main.stat().st_mtime_ns
    require(not t.run(status, "fix", "main.lite", "--apply")["applied"], "second apply")
    require(stamp == t.main.stat().st_mtime_ns, "second apply touched source")


def patch(base, name, start, end, replacement):
    digest = next(i["fingerprint"] for i in base["inputs"] if i["file"] == name)
    return {"version": 1, "base_snapshot": base["snapshot"], "files": [
        {"file": name, "original_fingerprint": digest, "edits": [
            {"start": start, "end": end, "replacement": replacement, "group": "one"}]}]}


def review(t, change, status, *scope):
    name = f"patch-{t.count}.json"
    save(t.work / name, change)
    return t.run(status, "impact", *(scope or ["main.lite"]), "--patch", name, "--json-version", "2")


def guards(t):
    raw = "\ufeff// 中文🦀\r\nint Main() { return 42; }\r\n".encode()
    t.main.write_bytes(raw)
    base = t.run(0, "impact", "main.lite", "--symbol", "Main")
    at = raw.index(b"42")
    good = patch(base, "main.lite", at, at+2, "41")
    dup = copy.deepcopy(good)
    dup["files"].extend(good["files"])
    result = review(t, dup, 0)["result"]
    require(result["after_ok"] and not result["behavior_verified"] and result["execution"] == "not_run", "false execution")
    for key, value in [("file", "../main.lite"), ("file", "other.lite"), ("original_fingerprint", "wrong")]:
        bad = copy.deepcopy(good)
        bad["files"][0][key] = value
        review(t, bad, 2)
    split = raw.index("🦀".encode())+1
    for key, value in [("group", " "), ("start", split), ("start", at+3), ("end", len(raw)+1), ("replacement", 1)]:
        bad = copy.deepcopy(good)
        bad["files"][0]["edits"][0][key] = value
        review(t, bad, 2)
    overlap = copy.deepcopy(good)
    overlap["files"].extend(patch(base, "main.lite", at+1, at+2, "0")["files"])
    review(t, overlap, 2)
    for kind in ("impact", "fix"):
        t.run(2, kind, "main.lite", "--apply", "--patch", "patch-1.json")
    require(raw == t.main.read_bytes(), "external candidate reached disk")
    t.main.write_bytes(raw.replace(b"42", b"43"))
    review(t, good, 2)


def stale(t):
    # A patch exported from either protocol can only be reviewed against
    # the same inputs. A legal-but-expired request is not a failed write.
    raw = b"int Main() { return 42; }\n"
    t.main.write_bytes(raw)
    path = t.work / "changes.json"
    base = t.run(0, "impact", "main.lite", "--symbol", "Main")
    edit = patch(base, "main.lite", raw.index(b"42"), raw.index(b"42")+2, "43")
    save(path, edit)
    cmd = ["impact", "main.lite", "--patch", path.name]
    t.run(0, *cmd, "--json-version", "2")
    current = raw.replace(b"42", b"41")
    t.main.write_bytes(current)
    for options in ([], ["--json-version", "1"], ["--json-version", "2"]):
        data = t.run(2, *cmd, *options)
        diag, = data["diagnostics"]
        require(diag["code"] == "E9001" and data["ok"] is False, "wrong impact failure")
        if options and options[-1] == "2":
            require(data["version"] == 2 and data["command"] == "impact" and
                    data["resolution"] == "error" and diag["reason"] == "stale_reference", "wrong stale v2")
        else:
            require(data["version"] == 1 and "reason" not in diag and
                    "resolution" not in data and "command" not in data, "v2 leaked into v1")
    fresh = t.run(0, "check", "main.lite", "--json-version", "2")
    edit["base_snapshot"] = fresh["snapshot"]
    save(path, edit)
    require(t.run(2, *cmd, "--json-version", "2")["diagnostics"][0]["reason"] == "stale_reference",
            "expired original fingerprint")
    invalid = t.run(2, *cmd, "--apply", "--json-version", "2")["diagnostics"][0]
    require(invalid["code"] == "E9001" and invalid["reason"] == "tool_error", "wrong option failure")
    require(t.main.read_bytes() == current and not (t.work / ".lite").exists(), "invalid review changed disk")


def changes(t):
    raw = b"int F(int x) { return x; }\nint Main() { return F(42); }\n"
    t.main.write_bytes(raw)
    base = t.run(0, "impact", "main.lite", "--offset", "4")
    require(len(base["references"]) == len(base["callers"]) == len(base["actual_calls"]) == 1, "direct calls")
    pos = raw.index(b")")
    change = patch(base, "main.lite", pos, pos, ", bool trace")
    failed = review(t, change, 1)["result"]
    require(not failed["after_ok"] and failed["unknown"] and failed["effects"] is None, "incomplete candidate")
    require([d["code"] for d in failed["diagnostic_changes"]["added"]] == ["E0109"], "wrong rejection")
    require("trace" in json.dumps(failed["contracts"]), "missing signature delta")
    pos = raw.index(b"return")
    effect = review(t, patch(base, "main.lite", pos, pos, 'print("trace"); '), 0)["result"]
    require(any(d["after"]["io"] == ["stdout"] for d in effect["effects"]), "missing output")
    require("output_protocol" in effect["retest"] and not effect["contracts"], "wrong retest")
    require(raw == t.main.read_bytes(), "impact wrote source")
    t.main.write_bytes(b"int Main() { let d = 0; return 42 / d; }")
    broken = t.run(1, "check", "main.lite", "--json-version", "2")
    pos = t.main.read_bytes().index(b"0")
    report = review(t, patch(broken, "main.lite", pos, pos+1, "1"), 1)
    require(broken["diagnostics"] == report["diagnostics"], "baseline errors lost")
    require(report["result"]["after_ok"] and not report["result"]["after_diagnostics"], "candidate did not recover")


def project(t):
    (t.work / "lite.toml").write_text('[project]\nname="app"\nsource="src"\n[targets]\na="cmd.a"\nb="cmd.b"\n')
    a, b, shared = "src/cmd/a/main.lite", "src/cmd/b/main.lite", "src/util/run.lite"
    sources = {a: "import util; int Main() { return util.Run() }", b: "import util; int Main() { return util.Run() }",
               shared: "pub int Run() { return 42 }"}
    for name, text in sources.items():
        p = t.work / name
        p.parent.mkdir(parents=True)
        p.write_bytes(text.encode())
    args = ["fix", "--project", "lite.toml", "--target", "a"]
    plan = t.run(1, *args)
    require(len(plan["groups"]) == 2, "wrong target plan")
    done = t.run(0, *args, "--apply")
    require(done["validated_targets"] == ["a", "b"], "incomplete write coverage")
    require((t.work/b).read_bytes() == sources[b].encode(), "changed unselected target")
    require((t.work/shared).read_bytes() == b"pub int Run() { return 42; }", "shared repair")
    t.run(0, "fix", "--project", "lite.toml", "--all-targets", "--apply")
    base = t.run(0, "impact", "--project", "lite.toml", "--all-targets", "--symbol", "util.Run")
    require(len(base["callers"]) == 2 and len(base["reverse_dependencies"]) == 2, "project callers")
    change = patch(base, shared, 23, 25, "43")
    result = review(t, change, 0, "--project", "lite.toml", "--all-targets")["result"]
    require(result["affected_targets"] == result["checked_targets"] == ["a","b"], "project comparison")


def paging(t):
    t.main.write_bytes(("int Main() { let item = 42;\n" + "".join(
        f"let x{i} = item;\n" for i in range(25)) + "return item; }").encode())
    args = ["impact","main.lite","--symbol","item","--json-version","2"]
    base = t.run(0, *args)
    cursor, sites = None, []
    for i in range(80):
        page = t.run(0, *args, "--max-bytes","2500", *(["--cursor",cursor] if cursor else []))
        sites.extend(page["result"]["references"])
        if i == 0:
            first = page["page"]["next_cursor"]
        cursor = page["page"].get("next_cursor")
        if not cursor:
            break
    require(not cursor and sites == base["result"]["references"], "pagination loss or duplicate")
    t.main.write_bytes(t.main.read_bytes().replace(b"42", b"43"))
    t.run(2,*args,"--max-bytes","2500","--cursor",first)


def multiline(t):
    helper = t.work / "helper.lite"
    source = b"import helper;\nint Main() {\n    let a = 1\n    let b = 2\n    return helper.Sum(a, b);\n}\n"
    library = b"pub int Sum(int a, int b) {\n    return a + b\n}\n"
    t.main.write_bytes(source)
    helper.write_bytes(library)
    plan = t.run(1, "fix", "main.lite")
    anchors = [(row["edits"][0]["file"], row["edits"][0]["start"]) for row in plan["groups"]]
    require(anchors == [("helper.lite", 44), ("main.lite", 41), ("main.lite", 55)], "missing or unordered fixes")
    reviewed = review(t, plan["changeset"], 1)
    require(reviewed["result"]["after_ok"] and not reviewed["result"]["before_ok"], "preview patch rejected")
    require(t.main.read_bytes() == source and helper.read_bytes() == library, "review touched sources")
    applied = t.run(0, "fix", "main.lite", "--apply")
    require(plan["inputs"] == applied["inputs"] and applied["groups"] == plan["groups"], "lost original plan")
    require(t.main.read_bytes() == source.replace(b"1\n", b"1;\n").replace(b"2\n", b"2;\n"), "wrong entry")
    require(helper.read_bytes() == library.replace(b"b\n", b"b;\n"), "wrong helper")


def alias(t):
    (t.work / "lite.toml").write_text('[project]\nname = "app"\nsource = "src"\n[targets]\na = "cmd.a"\nb = "cmd.b"\n')
    name = "src/cmd/a/main.lite"
    files = {
        name: "import first as math; int Main() { return math.Next(41); }",
        "src/cmd/b/main.lite": "import other; import bridge; int Main() { return bridge.Run(); }",
        "src/bridge/call.lite": "import first; pub int Run() { return first.Next(1); }",
        "src/first/math.lite": "pub int Next(int n) { return n+1; }",
        "src/other/math.lite": "pub int Next(int n) { return n+2; }",
    }
    for path, text in files.items():
        dest = t.work / path
        dest.parent.mkdir(parents=True)
        dest.write_bytes(text.encode())
    scope = ["--project", "lite.toml", "--all-targets"]
    base = t.run(0, "impact", *scope, "--symbol", "first.Next")
    require(any(row["review"] == "indirect" and len(row["path"]) == 2 for row in base["callers"]), "missing path")
    change = patch(base, name, 7, 12, "other")
    delta = review(t, change, 0, *scope)["result"]
    require(delta["affected_targets"] == ["a"] and delta["checked_targets"] == ["a","b"], "bad alias coverage")
    require(any(row["before"] and row["after"] and row["before"]["name"] == "Next" and
                row["before"]["definition"]["file"] == "src/first/math.lite" and
                row["after"]["definition"]["file"] == "src/other/math.lite"
                for row in delta["bindings"]), "silent rebind")
    require((t.work / name).read_bytes() == files[name].encode(), "alias edited")


def mapping(t):
    code = ("enum Fault { Bad, New } int Read(mut int i) throws Fault { return i; } "
            "int Work(mut int i) throws Fault { return Read(mut i)?(Fault.Bad); } int Main() { return Missing(); }")
    t.main.write_bytes(code.encode())
    base = t.run(1, "impact", "main.lite", "--symbol", "Read")
    start = code.index("Fault.Bad")
    delta = review(t, patch(base, "main.lite", start, start+9, "Fault.New"), 1)["result"]
    require(any(row["before"]["error_mapping"] == "Fault.Bad" and row["after"]["error_mapping"] == "Fault.New"
                for row in delta["calls"]), "lost error channel")


def dispatch(t):
    t.main.write_bytes(b"interface Reader { int Read(); } interface Other { int Read(); } "
                       b"type Both : Reader, Other { pub int Read() { return 42; } } "
                       b"int One<T>(T x) where T : Reader { return x.Read(); } "
                       b"int Two<T>(T x) where T : Other { return x.Read(); } "
                       b"int Main() { return One(Both()) + Two(Both()); }")
    result = t.run(0, "impact", "main.lite", "--symbol", "main.Reader")
    require([(row["instance"], row["callee"]) for row in result["actual_calls"]] ==
            [("One<Both>", "Both.Read")], "wrong contract")


def hardlink(t):
    t.main.write_bytes(b"int Main() { return 42 }")
    alias = t.work / "other.txt"
    os.link(t.main, alias)
    t.run(2,"fix","main.lite","--apply")
    require(t.main.read_bytes() == alias.read_bytes() == b"int Main() { return 42 }", "hard link changed")


def rollback(t):
    # Permit reads of the second destination but deny its replacement.
    # This exercises real publication and rollback without a compiler hook.
    import ctypes
    from ctypes import wintypes
    helper = t.work / "zhelper.lite"
    original = b"import zhelper; int Main() { return zhelper.F() }"
    dependency = b"pub int F() { return 42 }"
    t.main.write_bytes(original)
    helper.write_bytes(dependency)
    plan = t.run(1, "fix", "main.lite")
    require(len(plan["groups"]) == 2, "wrong rollback setup")
    second = t.work / plan["changeset"]["files"][1]["file"]
    api = ctypes.WinDLL("kernel32", use_last_error=True)
    api.CreateFileW.restype = wintypes.HANDLE
    api.CreateFileW.argtypes = (wintypes.LPCWSTR, wintypes.DWORD, wintypes.DWORD,
                                ctypes.c_void_p, wintypes.DWORD, wintypes.DWORD, wintypes.HANDLE)
    api.CloseHandle.argtypes = (wintypes.HANDLE,)
    handle = api.CreateFileW(str(second), 0x80000000, 3, None, 3, 0, None)
    require(handle != wintypes.HANDLE(-1).value, "handle setup failed")
    try:
        result = t.run(2, "fix", "main.lite", "--apply")
    finally:
        api.CloseHandle(handle)
    require("restored" in result["error"] and not result["applied"], "rollback not observed")
    require(t.main.read_bytes() == original and helper.read_bytes() == dependency, "rollback lost original")
    t.run(0, "fix", "main.lite", "--apply")


def blocked(t):
    (t.work / "lite.toml").write_text('[project]\nname = "both"\nsource = "src"\n[targets]\na = "a"\nb = "b"\n')
    selected = t.work / "src/a/main.lite"
    other = t.work / "src/b/main.lite"
    selected.parent.mkdir(parents=True)
    other.parent.mkdir(parents=True)
    initial = b"int Main() { return 42 }"
    selected.write_bytes(initial)
    other.write_bytes(("int Main() {\n" + "".join(f"let bad{i} = ;\n" for i in range(130)) + "return 0; }").encode())
    args = ["fix", "--project", "lite.toml", "--target", "a"]
    t.run(1, *args)
    t.run(2, *args, "--apply")
    require(initial == selected.read_bytes(), "incomplete target authorized write")


def behavior(t, native):
    raw = (b"import helper;\nbool Mark(bool fail) { print(\"arg\"); return fail; }\n"
           b"int Size(bool fail) throws helper.Fault { return helper.Read(Mark(fail))?.Size; }\n"
           b"int Run(bool fail) { return match (Size(fail)) { Ok(n) => n, Err(e) => e.Code }; }\n"
           b'int Main() { let a = Run(false); let b = Run(true); print($"{a} {b}"); return 0; }\n')
    (t.work / "helper.lite").write_bytes(
        b"pub type Fault { pub int Code; } pub type Item { pub int Size; }\n"
        b'pub Item Read(bool fail) throws Fault { print("read"); if (fail) { throw Fault(7); } return Item(42); }\n')
    t.main.write_bytes(raw)
    plan = t.run(1, "fix", "main.lite", "--no-gc")
    review(t, plan["changeset"], 1, "main.lite", "--no-gc")
    t.run(0, "fix", "main.lite", "--no-gc", "--apply")
    call = b"helper.Read(Mark(fail))?"
    require(t.main.read_bytes() == raw.replace(call, b"("+call+b")"), "changed call")
    command = [str(native.resolve()), "build", "main.lite", "--profile", "dev", "--no-cache",
               "--no-gc", "--linker", "lld", "--debug", "none", "--json", "--json-version", "2"]
    for kind in ("build", "run"):
        save(t.work / (kind + ".argv"), command)
        result = subprocess.run(command, cwd=t.work, capture_output=True, timeout=90)
        (t.work / (kind + ".stdout")).write_bytes(result.stdout)
        (t.work / (kind + ".stderr")).write_bytes(result.stderr)
        save(t.work / (kind + ".exit"), result.returncode)
        require(result.returncode == 0 and not result.stderr, kind)
        if kind == "build":
            data = json.loads(result.stdout)
            path = Path(data["output"]).resolve()
            require(path.is_relative_to(t.work) and data["publication"] == "published" and
                    hashlib.sha256(path.read_bytes()).hexdigest() == data["sha256"]["exe"], "unverified output")
            command = [str(path)]
        else:
            require(result.stdout.splitlines() == [b"arg", b"read", b"arg", b"read", b"42 7"], "wrong side effects")


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("exe", type=Path)
    parser.add_argument("--native", type=Path)
    parser.add_argument("--out", type=Path, required=True)
    args = parser.parse_args()
    t = Replay(args.exe, args.out)
    for line in CASES.read_text(encoding="utf8").splitlines():
        case = json.loads(line)
        t.case(case["name"], fix, case)
    for fn in (guards, stale, changes, project, paging, hardlink, multiline, alias, mapping, dispatch, blocked):
        t.case(fn.__name__, fn)
    if os.name == "nt":
        t.case("rollback", rollback)
    if args.native:
        t.case("behavior", behavior, args.native)
    print(t.count, "commands,", len(t.failures), "failures")
    save(t.out / "results.json", {"commands": t.count, "failures": t.failures})
    return int(bool(t.failures))


if __name__ == "__main__":
    raise SystemExit(main())
