"""Check the C semantic regressions against independent cases and the 0.6.0 Rust CLI."""

import argparse
import json
import os
from pathlib import Path
import subprocess
import time

ROOT = Path(__file__).resolve().parents[3]
JSON = ["--json", "--json-version", "2"]


def cases():
    handles = ("mutable type Node { mut int Id; mut Shared<Node>? Next; }\n"
               "int Main() { var writer = shared Node(1, null); let reader = writer; var alias = reader; ")
    for tag, stmt, expected in [
        ("replace", "var edit = writer; edit.Id = 2; alias = writer;", []),
        ("fresh", "alias = shared Node(42, null); return alias.Id;", []),
        ("readonly", "alias.Id = 2;", ["E0404"]),
        ("rebind", "alias = writer; alias.Id = 2;", ["E0404"]),
        ("chain", "var more = alias; more.Id = 2;", ["E0404"]),
        ("store", "writer.Next = alias;", ["E0404"]),
        ("upgrade", "writer = reader;", ["E0404"]),
        ("construct", "let n = shared Node(1, reader);", ["E0404"]),
        ("nullable", "writer.Next = writer; if (let n = reader.Next) { n.Id = 3; }", ["E0404"]),
        ("fixed", "reader = writer;", ["E0202"]),
    ]:
        end = " }" if tag == "fresh" else " return reader.Id; }"
        yield tag, handles + stmt + end, expected

    helper = "void Add(mut ListBuilder<int> b) { b.Add(1); }\n"
    for tag, stmt, bad in [
        ("remove", "b.RemoveLast();", True),
        ("reserve", "b.Reserve(4); b[0] = 1;", True),
        ("set", "b.Reserve(1); b.Set(0, 1);", True),
        ("clear", "b.Add(1); b.Clear(); b.RemoveLast();", True),
        ("get", "b.Add(1); b.RemoveLast(); b.Get(0);", True),
        ("index", "b.Add(1); b[0] = 2; b.Set(0, 3); b[1];", True),
        ("new", "b.Add(1); b = ListBuilder<int>(); b.RemoveLast();", True),
        ("move", "b.Add(1); let saved = List<int>.From(move b); saved[1];", True),
        ("snapshot", "b.Add(1); let saved = b.ToList(); b.Add(2); saved[1];", True),
        ("nested", "b.Add(b[0]);", True),
        ("pop", "b.Add(1); b.Reserve(7); b.RemoveLast();", False),
        ("safe", "b.TryGet(-1); b.IsValidIndex(1); b.IsValidRange(2, 1);", False),
        ("borrow", "Add(mut b); b.RemoveLast();", False),
        ("branch", "if (true) { b.Add(1); } b.RemoveLast();", False),
        ("loop", "while (b.Count < 1) { b.Add(1); } b.RemoveLast();", False),
    ]:
        yield tag, helper + "int Main() { var b = ListBuilder<int>(); " + stmt + " return 0; }", ["E1302"] if bad else []

    for tag, init in [("xs", "let xs = [1]; let v = xs[..];"),
                      ("text", 'let s = "abc"; let v = s.ViewBytes(0, 1);')]:
        for mutable in (True, False):
            mode = "mut " if mutable else ""
            yield tag + mode.strip(), (
                f"void Write<borrow T>({mode}T item) {{}}\n"
                f"int Main() {{ {init} Write({mode}v); return 0; }}"), ["E1503", "E0201"] if mutable else []

    for tag, text, errors in [
        ("missing", "import other; int Main() { return other.Sum(8, 12); }", ["E0601", "E0103"]),
        ("renamed", "import other as o; int Main() { return o.Sum(8, 12); }", ["E0601", "E0103"]),
        ("unused", "import other; int Main() { return 42; }", ["E0601"]),
        ("qualified", "import other; int Main() { let x: other.T = other.T(1); return 0; }",
         ["E0601", "E0103", "E0103"]),
        ("sums", "import math;\nimport other;\nint Main() {\n    let x = math.Sum(10, 12);\n"
         "    return math.Sum(x, other.Sum(8, 12));\n}\n", ["E0601", "E0103"]),
    ]:
        yield tag, text, errors


def execute(folder, label, command, env):
    (folder / f"{label}.json").write_text(json.dumps([str(a) for a in command]), encoding="utf-8")
    p = subprocess.run(command, cwd=folder, capture_output=True, timeout=120, env=env)
    (folder / f"{label}.stdout").write_bytes(p.stdout)
    (folder / f"{label}.stderr").write_bytes(p.stderr)
    (folder / f"{label}.exit").write_text(str(p.returncode), encoding="ascii")
    return p


def primary(d):
    site = d.get("primary", d)
    return d["code"], site["file"], site["start"], site["end"]


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--c0", type=Path, required=True, help="unpacked v0.6.0 development package")
    for tool in ("checker", "lite", "native"):
        ap.add_argument("--" + tool, type=Path, required=True)
    args = ap.parse_args()
    out = ROOT / "target/v07/C/semantics" / str(time.time_ns())
    out.mkdir(parents=True)
    print(out, flush=True)
    seed = args.c0.resolve() / "lite.exe"
    env = dict(os.environ, LITE_TOOLCHAIN=str(args.c0.resolve() / "toolchain"))
    failures = []
    total = 0
    for name, text, codes in cases():
        total += 1
        folder = out / name
        folder.mkdir()
        src = text.encode()
        (folder / "main.lite").write_bytes(src)
        (folder / "expected.json").write_text(json.dumps(codes), encoding="utf-8")
        if name == "sums":
            (folder / "math.lite").write_bytes(b"pub int Sum(int a, int b) { return a + b; }\n")
        checks = {}
        for side, tool in [("rust", seed), ("lite", args.lite), ("checker", args.checker)]:
            cmd = [tool.resolve(), "check", "main.lite", *JSON]
            if side == "checker":
                cmd = [tool.resolve(), "main.lite"]
            p = execute(folder, side, cmd, env)
            if side == "checker":
                rows = [json.loads(line) for line in p.stdout.splitlines()]
                ds = [d for d in rows if d["event"] == "Diagnostic"]
                if rows[-1]["errors"] != len(ds):
                    failures.append((name, "summary"))
            else:
                ds = json.loads(p.stdout)["diagnostics"]
            if side == "lite" and name in ("sums", "xsmut", "textmut", "rebind", "remove"):
                for d in ds:
                    reply = execute(folder, "explain-" + d["code"], [tool.resolve(), "explain",
                                    "main.lite", "--diagnostic", d["diagnostic_ref"], *JSON], env)
                    if reply.returncode != 1 or json.loads(reply.stdout)["resolution"] != "resolved":
                        failures.append((name, "lost diagnostic reference", d["code"]))
            checks[side] = [primary(d) for d in ds]
            expected = ["E0201"] if name == "fixed" and side == "checker" else codes
            if p.returncode != int(bool(codes)) or [d["code"] for d in ds] != expected:
                failures.append((name, side, p.returncode, checks[side]))
            if name in ("readonly", "rebind", "chain", "store", "upgrade", "construct"):
                if not ds or not ds[0]["related"] or ds[0]["related"][0]["start"] != src.index(b"reader"):
                    failures.append((name, side, "lost readonly origin"))
                elif side != "checker" and ds[0]["related"][0]["reason"] != "readonly_binding":
                    failures.append((name, side, "wrong permission witness"))
            if name == "sums" and (len(ds) != 2 or primary(ds[1])[2:] != (99, 102)):
                failures.append((name, side, "missing use"))
        if checks["rust"] != checks["lite"] or (name != "fixed" and checks["rust"] != checks["checker"]):
            failures.append((name, checks))
        if name in ["fresh", "pop", "branch", "loop", "borrow", "remove", "rebind", "clear"]:
            build = execute(folder, "native", [args.native.resolve(), "build", "main.lite", "--no-cache",
                            "--profile", "dev", "--linker", "lld", *JSON], env)
            report = json.loads(build.stdout)
            if codes:
                if build.returncode != 1 or report["output"] or report["stage"] != "generate":
                    failures.append((name, "generation gate"))
            elif build.returncode or not report["ok"]:
                failures.append((name, "build", report["message"]))
            else:
                exe = Path(report["output"]).resolve()
                if not exe.is_relative_to(folder):
                    raise RuntimeError("non-local test output")
                result = execute(folder, "run", [exe], env)
                if result.returncode != (42 if name == "fresh" else 0) or result.stdout or result.stderr:
                    failures.append((name, "runtime", result.returncode))
    report = dict(cases=total, failures=failures)
    (out / "summary.json").write_text(json.dumps(report, indent=2), encoding="utf-8")
    print(report)
    return int(bool(failures))


if __name__ == "__main__":
    raise SystemExit(main())
