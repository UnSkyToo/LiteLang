"""Black-box lexer v1 and I/O checks. Run with Python 3.11 in isolated mode.

The checked-in corpus and constructors below are the independent oracle.
Repository sources are opaque inputs for differential testing only. The report
keeps exact stdin, stdout and stderr, including failures (zlib + base64 for
large inputs). Event comparisons use decoded objects, never JSON spelling.
"""

import argparse
import base64
from concurrent.futures import ThreadPoolExecutor
from contextlib import ExitStack
import hashlib
from itertools import zip_longest
import json
import os
import random
from pathlib import Path
import re
import runpy
import subprocess
import sys
import tempfile
import zlib

ROOT = Path(__file__).resolve().parents[1]
CORPUS = ROOT / "tests" / "corpus"
FROZEN = ROOT / "tests/fixtures/v03/selfhost"
V04 = ROOT / "tests/fixtures/v04"
V05 = runpy.run_path(str(CORPUS / "lexer_v05.py"))
PROJECT = ROOT / "selfhost/src"
LIMIT = 64 * 1024 * 1024
BOM = b"\xef\xbb\xbf"
SOURCES = (
    "selfhost/lexer.lite", "selfhost/scanner.lite", "std/ascii.lite", "std/io.lite",
    "examples/add.lite", "examples/builder.lite", "examples/cycle.lite", "examples/player.lite",
)
BASELINE = "df1bae684f69f6f1e4112cbc6b2695ff5c7d5ce6"
SOURCE_DIGEST = "4aeb8f07fcf06c249b9341d19a8af6a0e2285a47cbdf87ff069a19895a3a0f9d"


def baseline_sources(folder):
    """Keep all eight v0.2.0 source inputs, including modules migrated in place."""
    if folder is not None:
        sources = {name: (folder / name).read_bytes() for name in SOURCES}
    else:
        sources = {name: subprocess.check_output(
            ["git", "cat-file", "blob", f"{BASELINE}:{name}"], cwd=ROOT, timeout=15
        ) for name in SOURCES}
    if hashlib.sha256(b"\0".join(sources.values())).hexdigest() != SOURCE_DIGEST:
        raise ValueError("expected original df1bae6 source bytes for --baseline-root")
    return sources


def event(kind, start, end, value=None):
    item = dict(kind=kind, start=start, end=end)
    if value is not None:
        item["code" if kind == "Error" else "value"] = value
    return item


def sequence(parts, separator=""):
    """Concatenate known lexemes, computing byte offsets before invoking either lexer."""
    source = bytearray()
    expected = []
    for kind, raw, *value in parts:
        if source:
            source.extend(separator.encode())
        start = len(source)
        source.extend(raw.encode())
        expected.append(event(kind, start, len(source), *value))
    expected.append(event("Eof", len(source), len(source)))
    return bytes(source), expected


def nested(depth, inner):
    # Each outer string opens one hole. The innermost string has no hole.
    parts = [("InterpolatedStart", '$"'), ("HoleStart", "{")] * (depth - 1)
    parts += [(inner, '"' if inner == "StringStart" else '$"'), ("StringEnd", '"')]
    parts += [("HoleEnd", "}"), ("StringEnd", '"')] * (depth - 1)
    data, events = sequence(parts)
    if depth == 65:
        events = events[:128] + [event("Error", 192, 193 if inner == "StringStart" else 194, "E0006")]
    return data, events


def independent_cases():
    for case in json.loads((CORPUS / "lexer.json").read_text(encoding="utf-8")):
        data = case["source"].encode() if "source" in case else bytes.fromhex(case["hex"])
        yield case["name"], data, [event(*row) for row in case["events"]]

    operators = "== != <= >= += -= && || => ? ( ) { } ; , . + - * / % = ! < >".split()
    yield "operators", *sequence(("Symbol", op) for op in operators)
    names = "unique foreach in break continue constructor Option List ListBuilder ListView Some None"
    yield "v03-words", *sequence((("Word", word) for word in names.split()), " ")
    yield "all-bytes", *sequence(("ByteLiteral", f"b'\\x{n:02X}'", n) for n in range(256))
    escapes = [(r"\0", 0), (r"\n", 10), (r"\r", 13), (r"\t", 9), (r"\\", 92), (r"\'", 39)]
    yield "simple-escapes", *sequence(
        (kind, f"{prefix}'{escape}'", value)
        for kind, prefix in (("ByteLiteral", "b"), ("CharLiteral", ""))
        for escape, value in escapes
    )
    yield "scalars", *sequence([
        ("CharLiteral", "'中'", 20013), ("CharLiteral", r"'\u4e2D'", 20013),
        ("CharLiteral", "'💡'", 128161), ("CharLiteral", r"'\u{1F4A1}'", 128161),
        ("CharLiteral", r"'\u{0}'", 0), ("CharLiteral", r"'\u{10FFFF}'", 0x10FFFF),
        ("CharLiteral", r"'\uD7FF'", 0xD7FF), ("CharLiteral", r"'\uE000'", 0xE000),
        ("CharLiteral", "'ÿ'", 255), ("ByteLiteral", r"b'\xff'", 255),
    ], " ")
    yield "string-escapes", *sequence([
        ("StringStart", '"'),
        ("Text", r"""//{}'\"\\\0\n\r\t\u4E2D\u{1f4a1}""", "//{}'\"\\\0\n\r\t中💡"),
        ("StringEnd", '"'),
    ])
    for inner in ("StringStart", "InterpolatedStart"):
        for depth in (64, 65):
            yield f"depth-{depth}-{inner}", *nested(depth, inner)

    # The invalid hex digit and the closing quote are outside the consumed escape.
    errors = [
        ("unknown", "💡", "E0001", 0, 4),
        ("nul", "\0x", "E0001", 0, 1),
        ("empty-char", "''", "E0009", 0, 2),
        ("empty-byte", "b''", "E0009", 0, 3),
        ("multi-char", "'ab'x", "E0009", 0, 4),
        ("multi-byte", "b'ab'", "E0009", 0, 5),
        ("grapheme", "'👩‍💻'", "E0009", 0, 13),
        ("char-eof", "'中", "E0009", 0, 4),
        ("byte-eof", "b'", "E0009", 0, 2),
        ("char-newline", "'x\n'", "E0009", 0, 2),
        ("byte-crlf", "b'xy\r\n'", "E0009", 0, 4),
        ("non-ascii-byte", "b'ÿ'", "E0010", 2, 4),
        ("wide-byte", "b'中'", "E0010", 2, 5),
        ("control-byte", "b'\t'", "E0010", 2, 3),
        ("hex-short", r"b'\xF'", "E0004", 2, 5),
        ("hex-bad", r"b'\xg0'", "E0004", 2, 4),
        ("hex-eof", r"b'\x0", "E0004", 2, 5),
        ("byte-unicode", r"b'\u0041'", "E0004", 2, 4),
        ("char-hex", r"'\x41'", "E0004", 1, 3),
        ("surrogate", r"'\uD800'", "E0004", 1, 7),
        ("scalar-overflow", r"'\u{110000}'", "E0004", 1, 11),
        ("char-bad-escape", r"'\q'", "E0004", 1, 3),
    ]
    for name, raw, code, start, end in errors:
        yield name, raw.encode(), [event("Error", start, end, code)]

    for name, raw, end in [
        ("escape-eof", '"\\', 2), ("string-hex", r'"\xFF"', 3),
        ("string-surrogate", r'"\uDFFF"', 7), ("unicode-eof", r'"\u{123', 7),
    ]:
        yield name, raw.encode(), [event("StringStart", 0, 1), event("Error", 1, end, "E0004")]

    for n, suffix in enumerate((b"\xc2", b"\xe4\xb8", b"\xf0\x9f\x92")):
        data = BOM + b"x" + suffix
        yield f"truncated-{n + 2}", data, [event("Error", 4, len(data), "E0000")]

    for name, raw in [("overlong", b"\xc0\x80"), ("too-high", b"\xf4\x90\x80\x80")]:
        yield name, raw, [event("Error", 0, 1, "E0000")]


KINDS = {
    "Word", "Digits", "Symbol", "StringStart", "InterpolatedStart", "StringEnd",
    "HoleStart", "HoleEnd", "Text", "ByteLiteral", "CharLiteral", "Eof", "Error",
}
DELIMITERS = {
    "StringStart": b'"', "InterpolatedStart": b'$"', "StringEnd": b'"',
    "HoleStart": b"{", "HoleEnd": b"}",
}
TRIVIA = re.compile(rb"[ \t\r\n\f]+|//[^\r\n]*")


def unique_fields(pairs):
    obj = dict(pairs)
    if len(obj) != len(pairs):
        raise ValueError("duplicate JSON field")
    return obj


def validate(item, data, cursor):
    kind = item.get("kind") if isinstance(item, dict) else None
    if not isinstance(kind, str) or kind not in KINDS:
        raise ValueError("unknown event")
    fields = {"kind", "start", "end"}
    if kind == "Error":
        fields.add("code")
    elif kind in ("ByteLiteral", "CharLiteral", "Text"):
        fields.add("value")
    if fields != item.keys():
        raise ValueError(f"wrong fields for {kind}")
    start, end = item["start"], item["end"]
    if type(start) is not int or type(end) is not int or not 0 <= start <= end <= len(data):
        raise ValueError("invalid byte range")
    if kind == "Error":
        if start == end or item["code"] not in (
            "E0000", "E0001", "E0002", "E0003", "E0004", "E0006", "E0009", "E0010",
        ):
            raise ValueError("invalid diagnostic")
        return  # An error may point back to an opening delimiter.
    if kind == "Eof":
        if start != len(data):
            raise ValueError("misplaced Eof")
    elif end == start:
        raise ValueError("non-advancing event")
    while cursor < start and (gap := TRIVIA.match(data, cursor)):
        cursor = gap.end()
    if start != cursor:
        raise ValueError(f"overlap or skipped token at byte {cursor}")
    if end < len(data) and 0x80 <= data[end] < 0xC0:
        raise ValueError("event splits a UTF-8 scalar")
    if kind == "Word" and not re.fullmatch(rb"[A-Za-z_][A-Za-z0-9_]*", data[start:end]):
        raise ValueError("invalid Word span")
    if kind == "Digits" and not data[start:end].isdigit():
        raise ValueError("invalid Digits span")
    if kind in DELIMITERS and data[start:end] != DELIMITERS[kind]:
        raise ValueError(f"wrong delimiter for {kind}")
    value = item.get("value")
    if kind == "Text":
        if type(value) is not str or not value:
            raise ValueError("expected non-empty text")
        value.encode("utf-8")  # Reject escaped unpaired surrogates.
    if kind in ("ByteLiteral", "CharLiteral"):
        maximum = 255 if kind == "ByteLiteral" else 0x10FFFF
        if type(value) is not int or not 0 <= value <= maximum or 0xD800 <= value <= 0xDFFF:
            raise ValueError(f"invalid {kind} value")


def decode_events(stdout, data):
    if not stdout.endswith(b"\n") or b"\r" in stdout:
        raise ValueError("expected UTF-8 JSON lines with LF terminators")
    cursor = 3 if data.startswith(BOM) else 0
    events = []
    for line, raw in enumerate(stdout.split(b"\n")[:-1], 1):
        try:
            if events and events[-1]["kind"] in ("Eof", "Error"):
                raise ValueError("event after terminal record")
            item = json.loads(raw.decode("utf-8"), object_pairs_hook=unique_fields)
            validate(item, data, cursor)
        except (ValueError, RecursionError) as exc:
            raise ValueError(f"line {line}: {exc}") from exc
        cursor = item["end"]
        events.append(item)
    if events[-1]["kind"] not in ("Eof", "Error"):
        raise ValueError("missing terminal record")
    return events


def first_difference(left, right):
    for line, (a, b) in enumerate(zip_longest(left, right), 1):
        if a != b:
            return dict(line=line, left=a, right=b)
    return None


def packed(data):
    if len(data) > 1024 * 1024:
        return {"size": len(data), "zlib_base64": base64.b64encode(zlib.compress(data)).decode("ascii")}
    try:
        return data.decode("utf-8")
    except UnicodeDecodeError:
        return {"hex": data.hex()}


def feed(pipe, data):
    try:
        with pipe:
            pipe.write(data)
    except BrokenPipeError:
        pass  # Early exits are checked against the expected status and output.


def execute(case, role, command, data, *, files=False, closed=(), timeout=15):
    """Drain both pipes concurrently, even while feeding stdin on Windows."""
    record = case[role] = dict(command=[str(x) for x in command], exit=None)
    limit = 4 * 1024 * 1024

    def failure(reason):
        case["failures"].append(f"{role}: {reason}")

    with ExitStack() as handles:
        def stream(name):
            if name in closed:
                reader, writer = os.pipe()
                os.close(reader)  # Before spawning, so even a 2-byte write must fail.
                return handles.enter_context(os.fdopen(writer, "wb"))
            if files:
                return handles.enter_context(tempfile.TemporaryFile())
            return subprocess.PIPE

        stdin, stdout, stderr = (stream(name) for name in ("stdin", "stdout", "stderr"))
        if files:
            stdin.write(data)
            stdin.seek(0)
        try:
            child = subprocess.Popen(command, stdin=stdin, stdout=stdout, stderr=stderr, cwd=ROOT)
        except OSError as exc:
            failure(str(exc))
            return None, b"", b""

        def drain(pipe):
            chunk = pipe.read(limit + 1)
            if len(chunk) > limit:
                child.kill()
            return chunk

        with child, ThreadPoolExecutor(max_workers=3) as workers:
            if child.stdin:
                sent = workers.submit(feed, child.stdin, data)
            reads = {name: workers.submit(drain, pipe) for name, pipe in
                     (("stdout", child.stdout), ("stderr", child.stderr)) if pipe}
            try:
                child.wait(timeout=timeout)
            except subprocess.TimeoutExpired:
                child.kill()
                child.wait()
                failure(f"timeout after {timeout}s")
            record["exit"] = child.returncode
            if child.stdin:
                try:
                    sent.result()
                except OSError as exc:
                    failure(f"stdin: {exc}")

            def output(name, dest):
                if name in closed:
                    return b""
                if files:
                    dest.seek(0)
                    raw = dest.read(limit + 1)
                else:
                    raw = reads[name].result()
                if len(raw) > limit:
                    failure(f"{name} exceeded {limit} bytes, capture truncated")
                record[name] = packed(raw)
                return raw

            return child.returncode, output("stdout", stdout), output("stderr", stderr)


def new_case(results, name, data, files=False, closed=()):
    case = dict(name=name, mode="file" if files else "pipe", closed=list(closed),
                stdin=packed(data), failures=[])
    results.append(case)
    return case


def mutations():
    """Mixed errors and delimiter boundaries, independent of both implementations."""
    r = random.Random(312)
    parts = [
        'x', '=>', '!', '//', 'b', 'A', '\0', '+', '\r', '\n', '💡', '中', '\v',
        '{', '}', "'", "b'", '"', r'\u{', '\\', '\ufeff', '\t', '\x1a', '&&', '%',
        '$"', '0', '_', '1', '\\x', '\\u', '\\q', '\\u123', '\\u{4}', "''", "$",
        "\\'", "\\0", " ", "/", "@", "\\n", '$"{', "}", "'💡'", "}!", '"', 'x', 'u', '\\x00',
    ]
    cases = ["".join(r.choices(parts, k=r.randrange(1, 42))).encode() for _ in range(320)]
    cases.extend((prefix + part + tail).encode() for prefix in ("b'", "'", '"', '$"')
                 for part in parts for tail in ("", "\\'"))
    return cases


def compare(results, args, name, data, expected, files=False, differential=False):
    case = new_case(results, name, data, files)
    case["independent_oracle"] = expected is not None
    status = int(expected is not None and expected[-1]["kind"] == "Error")
    case["expected_exit"] = status
    streams = {}
    for role, exe in (("reference", args.reference), ("lexer", args.lexer)):
        code, out, err = execute(case, role, [exe], data, files=files,
                                 timeout=120 if len(data) >= LIMIT else 15)
        if differential and role == "reference" and code in (0, 1):
            status = case["expected_exit"] = code
        if code != status or err:
            case["failures"].append(
                f"{role}: expected exit {status} and empty stderr, got {code}, {err[:100]!r}"
            )
        try:
            events = decode_events(out, data)
        except ValueError as exc:
            case["failures"].append(f"{role}: {exc}")
            continue
        streams[role] = events
        case[role]["events"] = len(events)
        if expected is not None and (diff := first_difference(expected, events)):
            case[role]["expected_vs_actual"] = diff
            case["failures"].append(f"{role}: oracle differs at line {diff['line']}")
        if events[-1]["kind"] != ("Error" if status else "Eof"):
            case["failures"].append(f"{role}: unexpected terminal record")
    if len(streams) == 2 and (diff := first_difference(streams["reference"], streams["lexer"])):
        case["reference_vs_lexer"] = diff
        case["failures"].append(f"implementations differ at line {diff['line']}")


def check_lexers(results, args):
    current = not (args.v03 or args.v04)
    for name, data, expected in independent_cases():
        compare(results, args, name, data, expected)
        if name in ("empty", "baseline-bom-crlf", "raw-controls", "utf8-before-lexical"):
            compare(results, args, name + "-file", data, expected, files=True)
    baseline = {}
    if args.stress:
        try:
            baseline = baseline_sources(args.baseline_root)
        except (OSError, ValueError, subprocess.SubprocessError) as exc:
            results.append(dict(name="df1bae6", failures=[f"{exc} (check --baseline-root)"]))
    for name in SOURCES:
        try:
            path = FROZEN / Path(name).name if name.startswith("selfhost/") else ROOT / name
            if not current and name.startswith("std/"):
                path = V04 / name
            data = path.read_bytes()
        except OSError as exc:
            results.append(dict(name=name, failures=[str(exc)]))
            continue
        label = name if args.v03 or name.startswith("std/") else path.relative_to(ROOT).as_posix()
        compare(results, args, label, data, None)
        if name in baseline and baseline[name] != data:
            compare(results, args, "v0.2.0/" + name, baseline[name], None)
    if not args.v03:
        # All new keywords and predefined names remain Word events in lexer v1.
        words = ("interface key where borrow as Key Equatable KeyValuePair InsertResult "
                 "Dictionary DictionaryBuilder Set SetBuilder")
        compare(results, args, "v04/words", *sequence((("Word", w) for w in words.split()), " "))
        compare(results, args, "v04/initializer", *sequence([
            ("Word", "Dictionary"), ("Symbol", "{"), ("Word", "key"), ("Symbol", ":"),
            ("Digits", "1"), ("Symbol", ","), ("Symbol", ".."), ("Word", "xs"),
            ("Symbol", "["), ("Symbol", ".."), ("Symbol", "]"), ("Symbol", "}"),
        ]))
        for base in (V04, ROOT) if current else (V04,):
            for folder in (base / "selfhost/src", base / "std"):
                for path in sorted(folder.rglob("*.lite")):
                    name = path.relative_to(ROOT if current else base).as_posix()
                    if path.is_file() and name not in SOURCES:
                        compare(results, args, name, path.read_bytes(), None)
    if current:
        for name, data, expected in V05["cases"]():
            compare(results, args, name, data, expected)
        compare(results, args, "v05/batch", (V04 / "controls/sample.lite").read_bytes(), None)
        for target in ("lexer", "parser", "resolver", "checker", "native", "lite"):
            driver = PROJECT / "cmd" / target / "main.lite"
            if not driver.is_file():
                raise ValueError(f"missing selfhost driver {driver}")
    data = BOM + b" " * (LIMIT - 4) + b"x"
    expected = [event("Word", LIMIT - 1, LIMIT), event("Eof", LIMIT, LIMIT)]
    compare(results, args, "at-limit", data, expected, files=True)
    if args.stress:
        for i, data in enumerate(mutations()):
            compare(results, args, f"generated-{i}", data, None, differential=True)


def build_probe(results, lite, folder, name, source):
    path = folder / (name + ".lite")
    path.write_bytes(source)
    case = new_case(results, "build-" + name, b"")
    case["source"] = source.decode("utf-8")
    code, _, _ = execute(case, "lite", [lite, "build", path, "--no-gc"], b"", timeout=180)
    exe = path.with_suffix(".exe")
    if code == 0 and exe.is_file():
        return exe
    case["failures"].append(f"build exited {code}, executable present: {exe.is_file()}")
    return None


ONE_DIAGNOSTIC = object()


def io_case(results, name, exe, data, expected, *, out=b"", err=b"", files=False, closed=()):
    case = new_case(results, name, data, files, closed)
    case["expected_exit"] = expected
    code, actual_out, actual_err = execute(case, "probe", [exe], data, files=files,
                                           closed=closed, timeout=120 if len(data) > LIMIT else 15)
    if code not in (expected if isinstance(expected, tuple) else (expected,)):
        case["failures"].append(f"exit {code}, expected {expected}")
    if actual_out != out:
        case["failures"].append(f"stdout mismatch, expected {len(out)} bytes, got {len(actual_out)}")
    if err is ONE_DIAGNOSTIC:
        if not (actual_err.strip() and actual_err.endswith(b"\n") and actual_err.count(b"\n") == 1
                and b"\r" not in actual_err):
            case["failures"].append("expected one stderr diagnostic with LF")
        try:
            actual_err.decode("utf-8")
        except UnicodeDecodeError:
            case["failures"].append("stderr is not UTF-8")
    elif err is not None and actual_err != err:
        case["failures"].append(f"stderr mismatch, expected {err!r}, got {actual_err[:100]!r}")


def check_cursor(results, lite, folder, scanner):
    (folder / "scanner.lite").write_bytes(scanner.read_bytes())
    source = r'''import scanner;

int Trial() throws scanner.Diagnostic {
    let source = "//中\n?.x";
    var cursor = scanner.CreateCursor();
    var trial = cursor;
    match (scanner.Next(source, mut trial)?) {
        scanner.LexStep.Found(token) => {
            if (token.Location.Start != 6 || token.Location.End != 8) { return 1; }
        }
        scanner.LexStep.End(_) => { return 2; }
    }
    if (scanner.Offset(cursor) != 0 || scanner.Offset(trial) != 8) { return 3; }
    cursor = trial;
    match (scanner.Next(source, mut cursor)?) {
        scanner.LexStep.Found(token) => {
            if (token.Location.Start != 8 || token.Location.End != 9) { return 4; }
        }
        scanner.LexStep.End(_) => { return 5; }
    }
    if (scanner.Offset(cursor) != 9 || scanner.Offset(trial) != 8) { return 6; }
    return 0;
}

int Main() {
    return match (Trial()) { Ok(n) => n, Err(_) => 7 };
}
'''
    exe = build_probe(results, lite, folder, "lookahead", source.encode())
    if exe:
        io_case(results, "cursor-copy", exe, b"", 0)

    path = folder / "private.lite"
    for name, statement, member in (
        ("constructor", "let forged = scanner.Cursor(0);", "Cursor"),
        ("read", "let pos = cursor.Position;", "Position"),
        ("write", "cursor.Position = 1;", "Position"),
    ):
        source = ("import scanner;\nint Main() {\n    var cursor = scanner.CreateCursor();\n"
                  f"    {statement}\n    return 0;\n}}\n")
        path.write_bytes(source.encode())
        case = new_case(results, "cursor-private-" + name, b"")
        case["source"] = source
        code, out, _ = execute(case, "lite", [lite, "check", path, "--no-gc", "--json"], b"")
        try:
            errors = json.loads(out)["diagnostics"]
            pos = source.encode().rindex(member.encode())
            if code == 1 and any(
                e["code"] in ("E0604", "E1201") and e["severity"] == "error"
                and Path(e["primary"]["file"]).name == path.name
                and e["primary"]["start"] <= pos < e["primary"]["end"] for e in errors
            ):
                continue
        except (ValueError, TypeError, KeyError):
            pass
        case["failures"].append(f"expected exit 1 and E0604/E1201 at {member}")


def check_io(results, args, folder):
    echo = build_probe(results, args.lite, folder, "echo", (CORPUS / "echo.lite").read_bytes())
    message = "完成\n".encode()
    if echo:
        raw = BOM + "中文\r\n\0\x1a💡".encode()
        for files in (True, False):
            io_case(results, "echo-" + ("file" if files else "pipe"), echo, raw, 0,
                    out=raw + b"\n", err=message, files=files)
        io_case(results, "stderr-closed", echo, raw, 22, out=raw + b"\n", closed=("stderr",))
        io_case(results, "echo-truncated", echo, BOM + b"x\xf0\x9f\x92", 25)

    for size in (2, 16385):
        payload = b"x" * (size - 1)
        if echo:
            io_case(results, f"write-{size}", echo, payload, 0, out=payload + b"\n", err=message)
            io_case(results, f"write-closed-{size}", echo, payload, 21, closed=("stdout",))
        # Exercise legacy print without imports or fallible calls.
        source = b'int Main() { print("' + payload + b'"); return 0; }\n'
        printer = build_probe(results, args.lite, folder, f"print{size}", source)
        if printer:
            io_case(results, f"print-{size}", printer, b"", 0, out=payload + b"\n")
            io_case(results, f"print-file-{size}", printer, b"", 0, out=payload + b"\n", files=True)
            io_case(results, f"print-closed-{size}", printer, b"", (1, 2),
                    closed=("stdout",), err=None)

    for name, data in (("eof", b""), ("lexical", b"x @"), ("encoding", b"\xff"),
                       ("many", b"x " * 16384)):
        io_case(results, "lexer-closed-" + name, args.lexer, data, 2,
                err=ONE_DIAGNOSTIC, closed=("stdout",))
    io_case(results, "lexer-both-closed", args.lexer, b"x=42", 2, closed=("stdout", "stderr"))

    # Count the BOM, and distinguish TooLarge from UTF-8 validation and truncated success.
    for name, first in (("over-limit", BOM), ("over-limit-invalid", b"\xff  ")):
        data = first + b" " * (LIMIT - 2)
        io_case(results, name, args.lexer, data, 2, files=True, err=ONE_DIAGNOSTIC)
        if echo:
            io_case(results, "echo-" + name, echo, data, 23)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--stress", action="store_true", help="include mixed inputs and df1bae6 sources")
    legacy = parser.add_mutually_exclusive_group()
    legacy.add_argument("--v03", action="store_true", help="replay the v0.3 corpus and frozen scanner only")
    legacy.add_argument("--v04", action="store_true", help="replay the v0.4 corpus and frozen scanner only")
    parser.add_argument("--baseline-root", type=Path,
                        help="df1bae6 source directory for --stress without local Git history")
    for option in ("--lite", "--reference", "--lexer", "--out"):
        parser.add_argument(option, required=True, type=lambda value: Path(value).resolve())
    args = parser.parse_args()
    args.out.parent.mkdir(parents=True, exist_ok=True)
    results = []
    try:
        for path in (args.lite, args.reference, args.lexer):
            if not path.is_file():
                raise FileNotFoundError(f"missing executable: {path}")
        if args.reference.samefile(args.lexer):
            raise ValueError("--reference and --lexer must be separate executables")
        check_lexers(results, args)
        with tempfile.TemporaryDirectory(dir=args.out.parent, prefix="lite-conformance-") as temp:
            check_io(results, args, Path(temp))
            root = V04 / "selfhost/src" if args.v04 else PROJECT
            scanner = FROZEN / "scanner.lite" if args.v03 else root / "syntax/scanner/scan.lite"
            check_cursor(results, args.lite, Path(temp), scanner)
    except (OSError, ValueError, subprocess.SubprocessError) as exc:
        results.append(dict(name="harness", failures=[str(exc)]))

    failures = [case for case in results if case["failures"]]
    report = dict(ok=not failures, total=len(results), failed=len(failures),
                  first_failure=failures[0]["name"] if failures else None, cases=results)
    args.out.write_text(json.dumps(report, ensure_ascii=True, indent=2) + "\n", encoding="utf-8")
    for case in failures:
        print(case["name"], *case["failures"], sep=": ", file=sys.stderr)
    print(f"{len(results)} checks, {len(failures)} failed. Report: {args.out}")
    return int(bool(failures))


if __name__ == "__main__":
    sys.exit(main())
