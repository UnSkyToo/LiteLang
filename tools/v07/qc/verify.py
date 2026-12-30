"""Run check/api against an explicit, locally built candidate, retaining raw evidence."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess

ROOT = Path(__file__).resolve().parents[3]
OUTPUT = ROOT / "target/v07/QC/verify"
V2 = ["--json", "--json-version", "2"]


def sha(data):
    return hashlib.sha256(data).hexdigest()


def parse(data):
    def unique(pairs):
        result = dict(pairs)
        assert len(pairs) == len(result), pairs
        return result
    return json.loads(data.decode("utf8"), object_pairs_hook=unique)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("exe", type=Path)
    parser.add_argument("--reference", type=Path, help="Frozen official v0.6.0 lite.exe")
    parser.add_argument("--project", type=Path, help="Read-only real project to check per target and merged")
    parser.add_argument("--queries", action="store_true", help="Exercise the integrated QT consumer")
    parser.add_argument("--other-exe", type=Path, help="Another integrated build to check tool-bound references")
    args = parser.parse_args()
    candidate = args.exe.resolve(strict=True)
    reference = args.reference.resolve(strict=True) if args.reference else None
    if args.other_exe and not args.queries:
        parser.error("--other-exe needs --queries")
    OUTPUT.mkdir(parents=True, exist_ok=True)
    for n in range(1, 10000):
        out = OUTPUT / f"{n:04d}"
        try:
            out.mkdir()
            break
        except FileExistsError:
            continue
    else:
        raise RuntimeError("run numbers exhausted")
    print(out, flush=True)
    case = out / "case"
    case.mkdir()
    reports = []
    env = {k: os.environ[k] for k in ("SystemRoot", "TEMP", "TMP") if k in os.environ}
    env["PATH"] = str(Path(env["SystemRoot"]) / "System32")

    def run(argv, status=0, *, exe=candidate, text=False):
        index = len(reports)
        stem = out / f"{index:04d}"
        result = subprocess.run([exe, *argv], cwd=case, env=env, capture_output=True, timeout=180)
        stem.with_suffix(".stdout").write_bytes(result.stdout)
        stem.with_suffix(".stderr").write_bytes(result.stderr)
        record = dict(id=index, exe=str(exe), args=argv, expected=status, actual=result.returncode,
                      stdout_bytes=len(result.stdout), stderr_bytes=len(result.stderr))
        reports.append(record)
        with (out / "commands.jsonl").open("a", encoding="utf8") as stream:
            print(json.dumps(record, ensure_ascii=False), file=stream)
        assert result.returncode == status, record
        if text:
            assert bool(result.stderr) == (status != 0) and bool(result.stdout) == (status == 0), record
            return (result.stdout or result.stderr).decode("utf8")
        assert not result.stderr and result.stdout.endswith(b"\n"), record
        data = parse(result.stdout)
        assert data["ok"] == (status == 0), record
        if status != 2 and "--max-bytes" in argv:
            assert len(result.stdout) <= int(argv[argv.index("--max-bytes") + 1]), record
        return data

    def put(path, source):
        file = case / path
        file.parent.mkdir(parents=True, exist_ok=True)
        file.write_bytes(source if isinstance(source, bytes) else source.encode("utf8"))

    def error(path, code, phase, reason, needle, extra=()):
        argv = ["check", path, *extra, *V2]
        result = run(argv, 1)
        assert not result["coverage"]["complete"] and result["version"] == 2, argv
        d = result["diagnostics"][0]
        assert (d["code"], d["phase"], d["reason"]) == (code, phase, reason), d
        start = (case / path).read_bytes().index(needle)
        assert d["primary"] == dict(file=path, start=start, end=start + len(needle)), d
        assert d["diagnostic_ref"].startswith("d2:sha256:"), d
        return d

    batch = (ROOT / "examples/batch.lite").read_bytes()
    assert len(batch) == 674
    for name in ("batch", "cycle", "player", "add"):
        shutil.copyfile(ROOT / f"examples/{name}.lite", case / f"{name}.lite")
    put("good.lite", "int Main() { return 42; }\n")
    put("broken.lite", "// 中💡\r\nint Main() { return true; }\r\n")
    put("empty.lite", b"")
    put("bad.lite", b"//a\xff")
    put("dup.lite", "int A(){return 1;} int A(){return 2;} int Main(){return 0;}")
    put("missing.lite", "import nowhere; int Main(){return 0;}")
    put("semi.lite", "int Main(){return 42}")
    put("perm.lite", batch.replace(b"var total", b"let total"))
    put("capture.lite", batch.replace(b"[limit] ", b""))
    put("overflow.lite", "int Main(){let x=2147483647; return x + 1;}")
    put("zero.lite", "int Main(){let n=2-2; return 1 / n;}")
    put("pick.lite", "T Pick<T>(T a,T b){return a;} int Main(){return Pick(b'A',66);}")
    put("second.lite", "U Choose<T,U>(T first,U a,U b){return a;} int Main(){return Choose(1,b'A',66);}")
    put("fixed.lite", "int Main() { let x = 41; x += 1; return x; }\n")
    put("write.lite", "void Visit(mut int n) {}\nint Main() { let x = 41; Visit(mut x); return x; }\n")
    put("z.lite", "import library; int Main(){return library.Answer();}")
    put("order.lite", "int Bad(){return true;} int Main(){let x = ; return 0;}")
    put("effects.lite", (ROOT / "tests/v04_language/providers.lite").read_bytes()
        + b"\nint Main(){return FromDisk();}\n")
    put("callbacks.lite", 'int Log(){print("called");return 1;}\n'
        "int Invoke(fn() -> int f){return f();}\n"
        "int Forward(fn() -> int f){return Invoke(f);}\n"
        "int Direct(){return Invoke(Log);}\n"
        "int Local(){let run=Log;return run();}\nint Main(){return 42;}\n")
    put("library.lite", "pub type Point { pub int X; pub constructor; }\n"
        "pub type Pair<T,U> where T : Equatable { T Left; U? Right; }\n"
        "int Helper(){return 42;} pub int Answer(){return Helper();}")
    assert run(["check", "good.lite"], text=True) == "good.lite OK (no GC)\n"
    assert "broken.lite:2:21 error[E0104]" in run(["check", "broken.lite"], 1, text=True)
    assert run(["check", "batch.lite", "--no-gc", *V2])["coverage"]["complete"]
    d = error("broken.lite", "E0104", "type", "return_type_mismatch", b"true")
    assert d["expected_type"] == "int" and d["actual_type"] == "bool"
    assert run(["check", "broken.lite", *V2], 1)["diagnostics"][0] == d
    assert run(["check", "broken.lite", "--no-gc", *V2], 1)["diagnostics"][0]["diagnostic_ref"] != d["diagnostic_ref"]
    error("empty.lite", "E0102", "type", "invalid_entry_point", b"")
    error("bad.lite", "E0000", "lexer", "invalid_utf8", b"\xff")
    error("missing.lite", "E0601", "name", "unresolved_module", b"nowhere")
    semi = error("semi.lite", "E0005", "parser", "missing_token", b"}")
    assert semi["fixes"][0]["edits"] == [dict(file="semi.lite", start=20, end=20, replacement=";")]
    error("overflow.lite", "E0301", "type", "integer_overflow", b"x + 1")
    zero = run(["check", "zero.lite", *V2], 1)["diagnostics"][0]
    assert zero["code"] == "E0302" and zero["primary"]["start"] == (case / "zero.lite").read_bytes().rindex(b"n")
    for name, code, start in [("perm", "E0201", 615), ("capture", "E1702", 634), ("dup", "E0101", 23)]:
        item = run(["check", name + ".lite", *V2], 1)["diagnostics"][0]
        assert item["code"] == code and item["primary"]["start"] == start and item["related"], item
        if name == "capture":
            assert [link["reason"] for link in item["related"]] == ["binding_declaration", "lambda"]
    pick = error("pick.lite", "E1002", "type", "inference_conflict", b"66")
    assert [row["type"] for row in pick["inference"]] == ["byte", "int"], pick
    assert pick["type_parameter"]["start"] == 7
    second = error("second.lite", "E1002", "type", "inference_conflict", b"66")
    assert second["type_parameter"] == dict(file="second.lite", start=11, end=12), second
    for file, expected, link in [("fixed", "E0202", "fixed_binding"), ("write", "E0201", "readonly_binding")]:
        d = run(["check", file + ".lite", *V2], 1)["diagnostics"][0]
        assert d["code"] == expected and d["related"][0]["reason"] == link
        assert not any(f["applicability"] == "automatic" for f in d["fixes"])
    for kind in ("api", "check"):
        assert [f["file"] for f in run([kind, "z.lite", *V2])["inputs"]] == ["z.lite", "library.lite"]
    if args.queries:
        origin = run(["check", "pick.lite", *V2], 1)
        token = pick["diagnostic_ref"]
        specific = ["pick.lite", "--diagnostic", token, "--json"]
        explained = run(["explain", *specific], 1)
        assert explained["snapshot"] == origin["snapshot"]
        assert explained["result"]["diagnostic"]["diagnostic_ref"] == token
        ctx = run(["context", *specific, "--intent", "fix", "--max-bytes", "8192"], 1)
        assert ctx["result"]["intent"] == "fix"
        run(["explain", *specific, "--no-gc"], 2)
        if args.other_exe:
            other = args.other_exe.resolve(strict=True)
            assert sha(other.read_bytes()) != sha(candidate.read_bytes())
            replacement = run(["check", "pick.lite", *V2], 1, exe=other)
            assert replacement["snapshot"] != origin["snapshot"]
            assert replacement["diagnostics"][0]["diagnostic_ref"] != token
            stale = run(["explain", *specific], 2, exe=other)
            assert stale["diagnostics"][0]["reason"] == "stale_reference"
        original = (case / "pick.lite").read_bytes()
        (out / "pick-original.lite").write_bytes(original)
        put("pick.lite", original.replace(b"66", b"67"))
        stale = run(["explain", *specific], 2)
        assert stale["diagnostics"][0]["reason"] == "stale_reference"
        assert run(["check", "pick.lite", *V2], 1)["diagnostics"][0]["diagnostic_ref"] != token
    assert [d["code"] for d in run(["check", "order.lite", "--json"], 1)["diagnostics"]] == ["E0104", "E0005"]
    cycle = run(["check", "cycle.lite", "--json"])
    assert [step["name"] for step in cycle["gc_path"]] == ["MakeCycle", "shared Node"]
    assert run(["check", "cycle.lite", "--no-gc", *V2], 1)["diagnostics"][0]["gc_path"] == cycle["gc_path"]
    for bad in [["--unknown"], ["--json", "--json"], ["--no-gc", "--no-gc"], ["--json-version", "3"],
                ["--json-version", "2", "--cursor", "x"], ["--max-bytes", "2048"], ["--target", "app"],
                ["--json-version", "2", "--max-bytes", "2147483648"], ["--all-targets"]]:
        run(["check", "good.lite", *bad, "--json"] if "--json" not in bad else ["check", "good.lite", *bad], 2)
    run(["check", "absent.lite", "--json"], 2)
    run(["check", "good.lite", "--bad"], 2, text=True)
    for verb in ("check", "api"):
        for path in ["batch.lite", "cycle.lite", "player.lite", "add.lite", "effects.lite", "callbacks.lite"]:
            request = [verb, path, "--json"]
            data = run(request)
            assert data["version"] == 1 and "result" not in data
            assert run([*request, "--json-version", "1"]) == data
            if reference:
                assert run(request, exe=reference) == data, request
    for name in ("ascii", "binary", "env", "fs", "identity", "io", "path", "process"):
        request = ["api", "std." + name, "--no-gc"]
        api = run(request)
        assert api["module"] == request[1] and api["stdlib_version"] == "0.7.0"
        if reference:
            old = run(request, exe=reference)
            assert old.pop("stdlib_version") == "0.6.0"
            api.pop("stdlib_version")
            assert old == api, request
    lib = run(["api", "library.lite"])
    assert [f["name"] for f in lib["functions"]] == ["Answer"]
    assert lib["types"][0]["constructible"] and lib["types"][1]["equatable_if"] == ["U"]
    assert not lib["types"][1]["fields"]
    put("lite.toml", '[project]\nname = "example"\nsource = "src"\n[targets]\napp = "app"\nother = "other"\n')
    put("src/app/main.lite", "int Main(){return 42;}\n" + "".join(f"pub int F{i}(){{return {i};}}\n" for i in range(30)))
    put("src/other/main.lite", "int Main(){return true;}")
    project = ["--project", "lite.toml"]
    single = [*project, "--target", "app"]
    assert run(["check", *single, *V2])["targets"] == ["app"]
    merged = run(["check", *project, "--all-targets", *V2], 1)
    assert [t["ok"] for t in merged["result"]["targets"]] == [True, False]
    assert merged["diagnostics"][0]["targets"] == ["other"]
    assert merged["diagnostics"][0]["diagnostic_ref"] != run(
        ["check", *project, "--target", "other", *V2], 1)["diagnostics"][0]["diagnostic_ref"]
    if args.queries:
        token = merged["diagnostics"][0]["diagnostic_ref"]
        stale = run(["explain", *project, "--target", "other", "--diagnostic", token, "--json"], 2)
        assert stale["diagnostics"][0]["reason"] == "stale_reference"
    run(["check", *single, "--all-targets", *V2], 2)
    run(["check", *project, *V2], 2)
    api = ["api", *single, *V2]
    full = run(api)["result"]["modules"][0]["functions"]
    assert len(full) == 30
    request = [*api, "--max-bytes", "4096"]
    cursor = ""
    details = []
    for page in range(40):
        report = run([*request, "--cursor", cursor] if cursor else request)
        if not page:
            descriptor = report["result"]["modules"][0]["functions"]
            assert descriptor == {"detail_path": "/result/modules/0/functions", "total": 30}
        details.extend(report["details"])
        cursor = report["page"].get("next_cursor")
        if not cursor:
            break
        if not page:
            run([*api, "--max-bytes", "4097", "--cursor", cursor], 2)
            run([*request, "--cursor", cursor + "x"], 2)
    assert not cursor and [row["item"] for row in details] == full
    assert [row["index"] for row in details] == list(range(30))
    required = run(["check", "good.lite", *V2, "--max-bytes", "1"], 2)["required_bytes"]
    run(["check", "good.lite", *V2, "--max-bytes", str(required)])
    if args.project:
        manifest = str(args.project.resolve(strict=True))
        request = ["--project", manifest]
        combined = run(["check", *request, "--all-targets", "--no-gc", *V2])
        assert combined["coverage"]["complete"]
        for row in combined["result"]["targets"]:
            target = row["target"]
            single = run(["check", *request, "--target", target, "--no-gc", *V2])
            assert single["result"]["targets"] == [row]
            assert [(f["file"], f["fingerprint"]) for f in single["inputs"]] == [
                (f["file"], f["fingerprint"]) for f in combined["inputs"] if target in f["targets"]]
    summary = dict(candidate_sha256=sha(candidate.read_bytes()), commands=len(reports),
                   reference=str(reference) if reference else None,
                   reference_sha256=sha(reference.read_bytes()) if reference else None, passed=True)
    (out / "summary.json").write_text(json.dumps(summary, indent=2), encoding="utf8")
    print(summary)


if __name__ == "__main__":
    main()
