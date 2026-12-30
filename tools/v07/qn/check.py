"""Isolated QN tests. Keep every input, subprocess stream and first difference."""
import argparse
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[2]
ENVELOPE = {"query", "version", "snapshot", "inputs", "diagnostics", "coverage", "page"}


def command(out, cwd, label, args, *, offline=True):
    env = os.environ.copy()
    if offline:
        env["LITE_LLC"] = str(out / "not-present.exe")
    run = subprocess.run(args, capture_output=True, cwd=cwd, timeout=180, env=env)
    path = out / label
    path.mkdir()
    (path / "stdout").write_bytes(run.stdout)
    (path / "stderr").write_bytes(run.stderr)
    (path / "command.json").write_text(json.dumps({
        "cwd": str(cwd), "argv": list(map(str, args)), "exit": run.returncode,
    }, indent=2), encoding="utf-8")
    return run


def build(out, lite):
    project = out / "probe"
    src = project / "src"
    for mod in ["json", "semantics", "syntax", "workspace"]:
        shutil.copytree(ROOT / "selfhost/src" / mod, src / mod)
    (src / "query").mkdir()
    for f in (ROOT / "selfhost/src/query").glob("names*.lite"):
        shutil.copyfile(f, src / "query" / f.name)
    query = ROOT / "selfhost/src/query"
    shutil.copyfile(query / "request.lite", src / "query/request.lite")
    shutil.copyfile(query / "batch.lite", src / "query/batch.lite")
    shutil.copyfile(HERE / "probe.lite", src / "query/probe.lite")
    (project / "lite.toml").write_bytes(
        b'[project]\nname = "probe"\nsource = "src"\n[targets]\nprobe = "query"\n')
    for mode in ("check", "build"):
        run = command(out, project, mode, [lite, mode, "--project", "lite.toml",
                      "--target", "probe", "--no-gc", "--json"], offline=False)
        if run.returncode:
            raise RuntimeError(f"{mode} failed, see {out / mode}")
    return project / ".lite/probe/probe.exe"


def write(path, data):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(data if isinstance(data, bytes) else data.encode("utf-8"))


def payload(run, version):
    assert run.stdout.endswith(b"\n") and run.stdout.count(b"\n") == 1
    data = json.loads(run.stdout)
    assert data["version"] == version
    if version == 2:
        assert data["ok"] == (run.returncode == 0)
        return data["result"]
    assert "result" not in data and "ok" not in data
    return {k: v for k, v in data.items() if k not in ENVELOPE}


def pages(out, candidate):
    cwd = out / "inputs/pages"
    body = "int Id(int x){return x;} int Main(){var n = 0;" + "n = Id(n);" * 90 + "return n;}"
    for version in (1, 2):
        write(cwd / "main.lite", body)
        args = [candidate, "references", "main.lite", "--symbol", "main.Id", "--json"]
        if version == 2:
            args.extend(["--json-version", "2"])
        label = f"pages-v{version}"
        entire = command(out, cwd, label, args)
        expected = payload(entire, version)["references"]
        assert entire.returncode == 0 and len(expected) == 90
        args.extend(["--max-bytes", "4096"])
        seen = []
        cursors = []
        while True:
            opts = [*args, "--cursor", cursors[-1]] if cursors else args
            part = command(out, cwd, f"{label}-{len(cursors)}", opts)
            assert part.returncode == 0 and len(part.stdout) <= 4096
            rows = payload(part, version)["references"]
            page = json.loads(part.stdout)["page"]
            assert rows and page["returned"] == len(rows)
            seen.extend(rows)
            if not page["truncated"]:
                break
            assert page["next_cursor"] not in cursors and len(seen) < len(expected)
            cursors.append(page["next_cursor"])
        assert cursors and seen == expected
        # Same length and offsets. Only the frozen input has changed.
        write(cwd / "main.lite", body.replace("n = 0", "n = 1"))
        stale = command(out, cwd, label + "-stale", [*args, "--cursor", cursors[0]])
        assert stale.returncode == 2


def exercise(out, lite, candidate, full, history):
    count = 0
    errors = []

    def query(case, kind, code=0, *, at=None, symbol=None, name=None, file=None,
              manifest=False, target=None, entry="main.lite", no_gc=False):
        nonlocal count
        count += 1
        label = f"{count:03}-{case}-{kind}"
        cwd = out / "inputs" / case
        inputs = [entry]
        if manifest:
            inputs = ["--project", "lite.toml", *(["--target", target] if target else ["--all-targets"])]
        args = [kind, *inputs, "--json"]
        if no_gc:
            args.append("--no-gc")
        if at is not None:
            args.extend(["--offset", str(at)])
        for flag, value in [("--symbol", symbol), ("--file", file), ("--name", name)]:
            if value is not None:
                args.extend([flag, value])
        data = None
        legacy = None
        for version in (1, 2):
            opts = args if version == 1 else [*args, "--json-version", "2"]
            ref = command(out, cwd, f"{label}-v{version}", [lite, *opts])
            assert ref.returncode == code, (label, ref.returncode, ref.stdout, ref.stderr)
            expected = payload(ref, version) if code != 2 else None
            run = command(out, cwd, f"{label}-actual{version}", [candidate, *opts])
            actual = None
            if code != 2 and run.stdout:
                actual = payload(run, version) if full else json.loads(run.stdout)
                if full:
                    current = json.loads(run.stdout)
                    if version == 1:
                        legacy = json.loads(ref.stdout)["snapshot"]
                        assert current["snapshot"] == legacy, (label, current["snapshot"], legacy)
                    elif lite != candidate:
                        assert current["snapshot"] != legacy, (label, "v1 key reused by v2")
            if run.returncode != code or actual != expected:
                errors.append((label, version, code, run.returncode, expected, actual))
                if len(errors) == 1:
                    write(out / "first-difference.json", json.dumps(errors[0], indent=2))
            if version == 1:
                data = actual
        return data

    def put(case, text, path="main.lite"):
        write(out / "inputs" / case / path, text)

    # Handwritten byte positions from docs/design/v0.4.0/queries.md.
    sums = ("import math;\nimport other;\nint Main() {\n    let x = math.Sum(10, 12);\n"
            "    return math.Sum(x, other.Sum(8, 12));\n}\n")
    add = "pub int Sum(int a, int b) { return a + b; }\n"
    for case in ("sums", "private", "partial"):
        put(case, sums)
        put(case, ("    " + add[4:]) if case == "private" else add, "math.lite")
        if case != "partial":
            put(case, add + "pub int Unused() { return 0; }\n", "other.lite")
    for byte, module, uses in [(57, "math", [57, 86]), (88, "math", [57, 86]), (99, "other", [99])]:
        result = query("sums", "definition", at=byte)
        assert result["symbol"]["definition"] == {"file": module + ".lite", "start": 8, "end": 11}
        r = query("sums", "references", at=byte)
        assert [(u["start"], u["role"]) for u in r["references"]] == [(x, "call") for x in uses]
    assert query("sums", "definition", 1, at=60)["reason"] == "no_identifier"
    for n, args in enumerate([["--offset", "57", "--symbol", "Sum"],
                              ["--offset", "57", "--json-version", "3"],
                              ["--file", "foreign.lite", "--offset", "57"]]):
        for tag, exe in [("v06", lite), ("actual", candidate)]:
            rejected = command(out, out / "inputs/sums", f"rejected-{n}-{tag}",
                               [exe, "definition", "main.lite", "--json", *args])
            assert rejected.returncode == 2, (tag, args, rejected.stdout)
    if full:
        pages(out, candidate)
    if not full:
        put("sums", json.dumps({"version": 2, "entry": "main.lite", "questions": [
            {"id": "search", "kind": "definition", "offset": 57}]}), "batch.json")
        args = ["query", "--batch", "batch.json", "--max-bytes", "4096"]
        session = command(out, out / "inputs/sums", "session", [candidate, *args])
        assert session.returncode == 0, session.stderr
        answers = json.loads(session.stdout)
        assert answers["before"] == answers["after"] > 0
        assert answers["reads"] == answers["parses"] == 3
        for key, option in [("legacy", []), ("no_gc", ["--no-gc"])]:
            reference = command(out, out / "inputs/sums", f"snapshot-{key}",
                                [lite, "references", "main.lite", "--offset", "57", "--json", *option])
            assert answers[key] == json.loads(reference.stdout)["snapshot"]
        assert answers["legacy"] != answers["no_gc"]
        for key, kind, at in [("definition", "definition", 57), ("references", "references", 57),
                              ("missing", "definition", 0)]:
            assert answers[key] == query("sums", kind, int(key == "missing"), at=at)
    assert query("sums", "references", symbol="other.Unused")["references"] == []
    assert "references" not in query("sums", "references", 1, symbol="other.Absent")
    assert query("sums", "definition", 1, symbol="Sum")["resolution"] == "ambiguous"
    assert query("private", "resolve", 1, at=57)["resolution"] == "inaccessible"
    assert len(query("partial", "references", 1, at=57)["references"]) == 2
    assert query("sums", "resolve", at=52)["symbol"]["kind"] == "alias"
    assert query("sums", "resolve", at=57)["lookup"][-2]["import"]["path"] == "math"
    assert [s["module"] for s in query("sums", "symbols", name="Sum")["symbols"]] == ["math", "other"]
    query("sums", "symbols", file="math.lite")
    query("sums", "deps")
    query("sums", "deps", symbol="math.Sum")
    query("sums", "deps", no_gc=True)
    query("sums", "implementations", 2, symbol="math.Sum")
    query("sums", "implementations", 2, at=27)
    query("sums", "references", at=27)
    put("construct", "import api; int Main() { let a = api.Token(1); return 0; }")
    put("construct", "pub type Token { int Value; }", "api.lite")
    assert query("construct", "resolve", 1, at=37)["use"]["role"] == "construct"
    put("中文 甲", "import std.ascii;\nint Main(){return 0;}\n")
    query("中文 甲", "deps", no_gc=True)

    batch = (ROOT / "examples/batch.lite").read_bytes()
    put("batch", batch, "batch.lite")
    for kind, at in [("definition", 602), ("references", 615), ("resolve", 409),
                     ("resolve", 631), ("symbols", None), ("implementations", 33)]:
        result = query("batch", kind, entry="batch.lite", at=at)
        if kind == "implementations":
            assert result["implementations"][0]["interface"] == "Sink<int>"
            dispatch, = result["instances"]
            assert dispatch["caller_type_arguments"] == ["int", "Total"]
            assert dispatch["declaration"] == "Total.Report" and dispatch["site"]["start"] == 404
    multi = (ROOT / "tests/fixtures/v04/controls/multi.lite").read_bytes()
    for case, order in [("ab", b"A, B"), ("ba", b"B, A")]:
        put(case, multi.replace(b"where T : A, B", b"where T : " + order))
        result = query(case, "definition", 1, at=146)
        assert [s["definition"]["start"] for s in result["candidates"]] == [18, 46]
        for start in (18, 46):
            assert query(case, "references", at=start)["references"][0]["start"] == 146
            instances = query(case, "implementations", at=start)["instances"]
            assert len(instances) == 1 and instances[0]["definition"]["start"] == 80
    put("lookalike", "interface R { int Read(); } type Live : R { pub int Read(){return 1;} } "
        "type Fake { pub int Read(){return 2;} } int Main(){return Live().Read();}")
    result = query("lookalike", "implementations", symbol="R")
    assert [x["name"] for x in result["implementations"]] == ["Live"] and not result["instances"]
    put("generic", "interface Reader { int Read(); }\n"
        "type Box<T> : Reader { T Value; pub int Read() { return 42; } }\n"
        "type Pair { int A; }\nint Run<T>(T x) where T : Reader { return x.Read(); }\n"
        "int Main() { let p = Pair(1); return Run(Box<int>(p.A)) + Run(Box<bool>(true)); }\n")
    instances = query("generic", "implementations", symbol="Reader")["instances"]
    assert [row["instance"] for row in instances] == ["Box$T1.Read", "Box$T2.Read"]
    assert [row["type_arguments"] for row in instances] == [["int"], ["bool"]]
    put("aliases", "import library as api;\nimport item as val;\n"
        "type A : api.Reader<val.X> { pub val.X Read(){return val.X();} }\nint Main(){return 0;}")
    put("aliases", "pub interface Reader<T> { T Read(); }\n", "library.lite")
    put("aliases", "pub type X { pub constructor; }", "item.lite")
    impl, = query("aliases", "implementations", symbol="Reader")["implementations"]
    assert impl["interface"] == "api.Reader<val.X>"
    put("dispatch", '[project]\nname="test"\nsource="src"\n[targets]\nalpha="a"\nbeta="b"\n', "lite.toml")
    put("dispatch", "pub interface Readable { int Read(); }\n"
        "pub int Run<T>(T arg) where T : Readable { return arg.Read(); }\n", "src/lib/run.lite")
    for owner in ("A", "B"):
        put("dispatch", "import lib;\ntype " + owner + " : lib.Readable { pub int Read(){return 1;} }\n"
            "int Main(){return lib.Run(" + owner + "());}\n", f"src/{owner.lower()}/main.lite")
    for target in (None, "alpha", "beta"):
        result = query("dispatch", "implementations", manifest=True, target=target, symbol="lib.Readable")
        assert [(r["target"], r["caller_type_arguments"], r["declaration"]) for r in result["instances"]] == [
            (t, [name], name + ".Read") for t, name in [("alpha", "A"), ("beta", "B")]
            if not target or t == target]
    for case, damage in [("partial-dispatch", "int Wrong(){return true;}\n"),
                         ("missing-module", "import absent;\n")]:
        inputs = out / "inputs"
        shutil.copytree(inputs / "dispatch", inputs / case)
        path = inputs / case / "src/b/main.lite"
        original = path.read_text(encoding="utf-8")
        write(path, damage + original if damage.startswith("import") else original + damage)
        result = query(case, "implementations", 1, manifest=True, symbol="lib.Readable")
        assert [r["target"] for r in result["instances"]] == ["alpha"]
        assert [r["name"] for r in result["implementations"]] == ["A", "B"]
    put("bad-body", multi + b"\nint Wrong(){return true;}\n")
    result = query("bad-body", "implementations", 1, symbol="A")
    assert len(result["implementations"]) == 1 and result["instances"] == []
    put("moves", "void Take(move int x) {} void Fill(mut int x) {} int Main() { "
        "var n = 1; n = 2; Fill(mut n); Take(move n); return 0; }")
    # E0203 rejects moving int. All three name roles still survive.
    refs = query("moves", "references", 1, symbol="main.Main.n")["references"]
    assert [r["role"] for r in refs] == ["write", "write", "move"]
    put("owned", "void Take(move StringBuilder x) {} int Main() { "
        "var n = StringBuilder(); n.Append(\"a\"); Take(move n); return 0; }")
    refs = query("owned", "references", symbol="main.Main.n")["references"]
    assert [r["role"] for r in refs] == ["read", "move"]
    assert query("owned", "definition", at=75)["symbol"]["kind"] == "builtin"
    put("broken", "int Main() { let x = Missing(); return x.Read(); }")
    query("broken", "resolve", 1, at=41)
    query("broken", "definition", 1, at=21)
    put("pair", "type Pair { int A; } int Main() { let p = Pair(42); let Pair { A: a } = p; return a; }")
    assert query("pair", "definition", at=63)["symbol"]["kind"] == "field"
    assert query("pair", "definition", at=66)["symbol"]["kind"] == "local"
    query("pair", "references", symbol="main.Pair.A")

    alpha = "src/cmd/alpha/main.lite"
    for module in ("first", "other"):
        put(module, '[project]\nname = "test"\nsource = "src"\n[targets]\n'
            'alpha = "cmd.alpha"\nbeta = "cmd.beta"\n', "lite.toml")
        text = (f"\ufeffimport {module} as math;\r\n// 中文 Next\r\n"
                'int Main() { print("Next"); return math // trivia\r\n . Next(1); }\r\n').encode()
        put(module, text, alpha)
        put(module, "import bridge; import other as math; int Main(){return math.Next(bridge.Run());}",
            "src/cmd/beta/main.lite")
        put(module, "import first; pub int Run(){return first.Next(2);}", "src/bridge/run.lite")
        for unit in ("first", "other"):
            put(module, "pub int Next(int n){return n+1;}", f"src/{unit}/ops.lite")
        for target in (None, "alpha"):
            result = query(module, "resolve", manifest=True, target=target, file=alpha, at=text.rindex(b"Next"))
            assert result["symbol"]["module"] == module
            assert result["lookup"][-2]["alias_definition"]["start"] == 19
        for byte in (text.index(b"Next"), text.index(b'"Next') + 1):
            assert query(module, "definition", 1, manifest=True, file=alpha, at=byte)["resolution"] == "missing"
        result = query(module, "deps", manifest=True)
        beta = next(m for m in result["modules"] if m["module"] == "cmd.beta")
        assert beta["transitive"] == ["bridge", "first", "other"]
        query(module, "references", manifest=True, symbol="first.Next")
        query(module, "symbols", manifest=True, name="Next")
    if history:
        shutil.copytree(history, out / "inputs/compiler", ignore=shutil.ignore_patterns(".lite"))
        for target in ("lexer", "parser", "resolver", "checker", "native", None):
            result = query("compiler", "references", manifest=True, target=target,
                           symbol="syntax.scanner.Next")
            assert result["symbol"]["definition"]["file"] == "src/syntax/scanner/scan.lite"
            if target:
                assert all(u["targets"] == [target] for u in result["references"])
            else:
                assert any(u["file"] == "src/cmd/lexer/main.lite" and u["targets"] == ["lexer"]
                           for u in result["references"])
    write(out / "summary.json", json.dumps({"cases": count, "errors": errors}, indent=2))
    if errors:
        raise AssertionError(f"{len(errors)} differences in {count} cases, see {out}")
    print(f"{count} cases, default v1 and explicit v2 payloads verified")


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--lite", type=Path, default=ROOT / "target/release/lite.exe")
    parser.add_argument("--history", type=Path, help="v0.6.0 five-target selfhost directory")
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--candidate", type=Path, help="full CLI instead of the isolated probe")
    mode.add_argument("--probe", type=Path, help="already built probe")
    args = parser.parse_args()
    base = ROOT / "target/v07/QN/navigation"
    base.mkdir(parents=True, exist_ok=True)
    out = Path(tempfile.mkdtemp(dir=base, prefix="run-"))
    print(out, flush=True)
    lite = args.lite.resolve(strict=True)
    exe = args.candidate or args.probe or build(out, lite)
    exercise(out, lite, exe.resolve(strict=True), args.candidate is not None, args.history)


if __name__ == "__main__":
    main()
