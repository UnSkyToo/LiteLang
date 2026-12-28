"""Replay the three recorded, restricted-context edits on disposable copies."""
import argparse
import json
import os
from pathlib import Path
import subprocess
import tempfile


ROOT = Path(__file__).resolve().parents[1]
HIDDEN = (
    b"", b"x=42", b'=> "=>" // =>\r\n== =>', b'$"=>{x=>y}!"', b"x @",
    '\ufeff// 中\r\nx "a\\q"'.encode(), b"\xef\xbb\xbf\xff", b'"unfinished',
)


def prepare(task, scanner, lexer):
    if task == "arrow":
        scanner = scanner.replace("Word, Digits, Symbol,", "Word, Digits, Symbol, Arrow,")
        scanner = scanner.replace("        return TokenKind.Symbol;",
                                  "        if (b == b'=' && source.ByteAt(start + 1) == b'>') { return TokenKind.Arrow; }\n"
                                  "        return TokenKind.Symbol;")
    elif task == "propagate":
        lexer = lexer.replace("scanner.Next(source, mut cursor)?(RunError.Lexical)", "scanner.Next(source, mut cursor)")
    elif task == "debug":
        lexer = lexer.replace("    ScanAndEmit(source)?;",
                              '    io.WriteLine("lexer start")?(RunError.Output);\n    ScanAndEmit(source)?;')
    return scanner, lexer


def run(*args, data=b"", code=0):
    p = subprocess.run(args, input=data, capture_output=True, timeout=30)
    assert p.returncode == code, (args, p.returncode, p.stderr, p.stdout[:3000])
    return p


def check_closed(exe, stream, data):
    reader, writer = os.pipe()
    os.close(reader)
    handles = dict(stdout=subprocess.PIPE, stderr=subprocess.PIPE)
    handles[stream] = writer
    try:
        p = subprocess.run([exe], input=data, timeout=10, **handles)
        assert p.returncode == 2, (stream, p.returncode)
    finally:
        os.close(writer)


def replay(lite, reference, folder, task, repair):
    folder.mkdir()
    source = ROOT / "tests/fixtures/v03/selfhost"
    scanner, lexer = prepare(task, (source / "scanner.lite").read_text(encoding="utf8"),
                             (source / "lexer.lite").read_text(encoding="utf8"))
    file = folder / "lexer.lite"
    exe = file.with_suffix(".exe")
    file.write_bytes(lexer.encode())
    (folder / "scanner.lite").write_bytes(scanner.encode())
    initial = json.loads(run(lite, "check", file, "--no-gc", "--json", code=int(task != "debug")).stdout)
    errors = initial["diagnostics"]
    if task == "arrow":
        assert len(errors) == 2 and errors[0]["primary"] != errors[1]["primary"]
        assert all(e["code"] == "E0701" and e["missing_variants"] == ["Arrow"]
                   and e["related"][0]["file"] == "scanner.lite" for e in errors)
    elif task == "propagate":
        assert errors[0]["code"] == "E0801" and errors[0]["actual_type"] == "scanner.Diagnostic"
        assert errors[0]["expected_type"] == "RunError"
        assert any(r["file"] == "scanner.lite" for r in errors[0]["related"])
    else:
        run(lite, "build", file, "--no-gc")
        assert run(exe, data=b"x").stdout.startswith(b"lexer start\n")
    for edit in repair["edits"]:
        assert lexer.count(edit["before"]) == 1
        lexer = lexer.replace(edit["before"], edit["after"])
    assert lexer.count("scanner.Next(source, mut cursor)") == 1
    file.write_bytes(lexer.encode())
    run(lite, "build", file, "--no-gc")
    for data in HIDDEN:
        oracle = subprocess.run([reference], input=data, capture_output=True, timeout=10)
        assert oracle.returncode in (0, 1)
        expected = [json.loads(line) for line in oracle.stdout.splitlines()]
        if task == "arrow":
            for event in expected:
                if event["kind"] == "Symbol" and data[event["start"]:event["end"]] == b"=>":
                    event["kind"] = "Arrow"
        actual = run(exe, data=data, code=oracle.returncode)
        assert [json.loads(line) for line in actual.stdout.splitlines()] == expected
        assert actual.stderr == (b"lexer start\n" if task == "debug" and b"\xff" not in data else b"")
    check_closed(exe, "stdout", b"x @")
    if task == "debug":
        check_closed(exe, "stderr", b"x")
    return {"task": task, "check_before": initial, "repairs": 1, "extra_reads": repair["extra_reads"],
            "lines_changed_or_added": len(repair["edits"]), "hidden_inputs": len(HIDDEN),
            "closed_stdout": 2, "closed_stderr": 2 if task == "debug" else None}


if __name__ == "__main__":
    if not __debug__:
        raise RuntimeError("verification requires assertions")
    parser = argparse.ArgumentParser()
    for flag in ("--lite", "--reference", "--out"):
        parser.add_argument(flag, type=Path, required=True)
    args = parser.parse_args()
    edits = json.loads((ROOT / "tests/ai/repairs.json").read_text(encoding="utf8"))
    assert set(edits) == {"arrow", "propagate", "debug"}
    args.out.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=args.out.resolve().parent, prefix="ai-replay-") as tmp:
        results = [replay(args.lite.resolve(), args.reference.resolve(), Path(tmp) / task, task, repair)
                   for task, repair in edits.items()]
    args.out.write_text(json.dumps(results, ensure_ascii=False, indent=2) + "\n", encoding="utf8")
    print(f"AI repair replays: {len(results)} passed")
