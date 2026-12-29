"""External observer side of A32. No input to a compiler comes from a report."""

import base64
from functools import partial
import gzip
import hashlib
import importlib.util
import io
import json
from pathlib import Path
import re
import subprocess
import tempfile
from types import SimpleNamespace
import zipfile

ROOT = Path(__file__).resolve().parents[2]
BASE = "2bbf49278dbd1ea74c31f2c3a87fa918c3d50221"
SCANNER = Path("src/syntax/scanner/scan.lite")
ENTRY = Path("src/cmd/lexer/main.lite")
# SHA-256 over sorted (name, mode, closed streams, stdin digest, source digest)
# rows of the 959 v0.5.0 inputs. No outputs or implementation IDs are included.
HISTORICAL = "d15c361359340ae16773f893fe140ad539957a006cee7a00e0ab197c40d12634"
LEXICAL = "378a91de2a92abb78f9e463cd339686ed6b537474405285d2c8a3f7aa5099437"


def harness():
    # Each run gets private callbacks. Keep conformance.py's case constructors,
    # independent assertions, strict decoder and concurrent bounded pipe drains.
    spec = importlib.util.spec_from_file_location("lexer_v1", ROOT / "tools/conformance.py")
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def digest(data):
    return hashlib.sha256(data).hexdigest()


def key(name, data, files=False, closed=(), source=b""):
    return name, "file" if files else "pipe", tuple(closed), digest(data), digest(source)


def fingerprint(rows):
    return digest(json.dumps(sorted(rows), separators=(",", ":")).encode())


def historical_sources():
    sources = harness().SOURCES
    raw = subprocess.check_output(
        ["git", "archive", "--format=zip", BASE, "selfhost/src", "std", "examples"],
        cwd=ROOT, timeout=30)
    with zipfile.ZipFile(io.BytesIO(raw)) as z:
        return {p: z.read(p) for p in z.namelist()
                if p.endswith(".lite") and (not p.startswith("examples/") or p in sources)}


def wire(events):
    """Serialize from independently decoded events in cmd.lexer field order."""
    lines = []
    for item in events:
        row = {k: item[k] for k in ("kind", "code", "start", "end", "value") if k in item}
        line = json.dumps(row, separators=(",", ":"), ensure_ascii=False)
        # JSON's five short control escapes have long spellings in WriteJsonValue.
        line = re.sub(r'\\(["\\/bfnrt])', lambda m: (
            "\\u%04x" % ord(json.loads('"' + m[0] + '"')) if m[1] in "bfnrt" else m[0]), line)
        lines.append(line + "\n")
    return "".join(lines).encode()


def difference(expected, actual):
    if expected == actual:
        return None
    offset = next((i for i, (x, y) in enumerate(zip(expected, actual)) if x != y),
                  min(len(expected), len(actual)))
    return dict(offset=offset, expected=expected[offset:offset+32].hex(),
                actual=actual[offset:offset+32].hex())


def variants(change):
    # Seven fixed probes plus controls for a separate, held-out logic edit.
    for name, raw, rows in [
        ("arrow", b"->", [("Symbol", 0, 1), ("Symbol", 1, 2)] if change == "arrow"
         else [("Symbol", 0, 2)]),
        ("fat-arrow", b"=>", [("Symbol", 0, 2)]),
        ("empty", b"", []),
        ("text", b'"x"', [("StringStart", 0, 1), ("Text", 1, 2, "x"), ("StringEnd", 2, 3)]),
        ("escaped", '"中\\n"'.encode(),
         [("StringStart", 0, 1), ("Text", 1, 6, "中\n"), ("StringEnd", 6, 7)]),
        ("bad", b"@", [("Error", 0, 1, "E0001")]),
        ("invalid", b"\xff", [("Error", 0, 1, "E0000")]),
        ("range", b"1..2", [("Digits", 0, 1)] +
         ([("Symbol", 1, 2), ("Symbol", 2, 3)] if change == "held" else [("Symbol", 1, 3)]) +
         [("Digits", 3, 4)]),
        ("optional", b"?.", [("Symbol", 0, 2)]),
        ("hole", b'$"{..}"', [("InterpolatedStart", 0, 2), ("HoleStart", 2, 3)] +
         ([("Symbol", 3, 4), ("Symbol", 4, 5)] if change == "held" else [("Symbol", 3, 5)]) +
         [("HoleEnd", 5, 6), ("StringEnd", 6, 7)]),
    ]:
        events = [dict(kind=k, start=a, end=b, **({"code" if k == "Error" else "value": v[0]}
                                                 if v else {})) for k, a, b, *v in rows]
        status = int(bool(events and events[-1]["kind"] == "Error"))
        if not status:
            events.append(dict(kind="Eof", start=len(raw), end=len(raw)))
        yield name, raw, status, wire(events)


def mutate(data, change):
    before, after = {
        "arrow": (b"(first == b'=' || first == b'-')", b"(first == b'=')"),
        "held": (b"(first == b'.' && second == b'.')", b"(first == b'.' && second == b'~')"),
        "invalid": (b"return b == b'_' || ascii.IsLetter(b);", b"return unknownLetter(b);"),
    }[change]
    if data.count(before) != 1:
        raise ValueError(f"missing unique edit site for {change}")
    return data.replace(before, after)


def isolated_io(module, folder, env):
    # No inherited compiler variables and no shared checkout as run directory.
    work = folder / "run"
    work.mkdir()
    module.tempfile = SimpleNamespace(TemporaryFile=partial(tempfile.TemporaryFile, dir=work))

    def popen(*args, **kwargs):
        kwargs.update(cwd=work, env=dict(env, TEMP=str(work), TMP=str(work)))
        return subprocess.Popen(*args, **kwargs)

    module.subprocess = SimpleNamespace(Popen=popen, PIPE=subprocess.PIPE,
                                        TimeoutExpired=subprocess.TimeoutExpired,
                                        check_output=subprocess.check_output,
                                        SubprocessError=subprocess.SubprocessError)


def run_variants(lexer, folder, env, change):
    m = harness()
    work = folder / "controls"
    work.mkdir()
    isolated_io(m, work, env)
    rows = []
    for name, raw, status, expected in variants(change):
        row = m.new_case(rows, name, raw)
        row.update(expected_exit=status, expected_stdout=m.packed(expected), expected_stderr="")
        code, out, err = m.execute(row, "lexer", [lexer], raw)
        if (code, out, err) != (status, expected, b""):
            row.update(first_byte=difference(expected, out))
            row["failures"].append("exit or raw stream differs")
    (folder / "variants.json").write_text(json.dumps(rows, indent=2), encoding="ascii")
    return [r["name"] for r in rows if r["failures"]]


def run_suite(lexer, reference, project, std, folder, env, compile_probe, *, io_checks=True):
    """Run the union, testing a shared input once per profile.

    compile_probe(name, files, rejected) builds in a separate clean tree and
    returns (exit, stdout, stderr, exe). The reference only receives stdin.
    """
    m = harness()
    isolated_io(m, folder, env)
    old = historical_sources()
    args = SimpleNamespace(reference=reference, lexer=lexer, lite=None, stress=True,
                           baseline_root=None, v03=False, v04=False, v05=False)
    failures, historic, current, extra = [], set(), set(), set()
    archive = folder / "cases.jsonl.gz"
    compare = m.compare

    def emit(row, groups):
        row["coverage"] = groups
        log.write(json.dumps(row, separators=(",", ":")) + "\n")
        if row["failures"]:
            log.flush()
            failures.append((row["name"], row["failures"]))

    def test(name, data, expected, files, differential, groups):
        identity = key(name, data, files)
        for group in groups:
            bucket = {"historical": historic, "current": current, "extra": extra}[group]
            if identity in bucket:
                raise ValueError(f"duplicate case {group} {name}")
            bucket.add(identity)
        rows = []
        compare(rows, args, name, data, expected, files, differential)
        row, = rows
        if expected is not None:
            row["expected"] = m.packed(wire(expected))
        emit(row, groups)

    def collect(_, options, name, data, expected, files=False, differential=False):
        # Repository sources remain opaque. A caller may supply the same
        # project from a freshly unpacked package instead of the workspace.
        if name.startswith(("selfhost/src/", "std/", "examples/")):
            return
        test(name, data, expected, files, differential, ["historical", "current"])

    execute = m.execute

    def traced(case, role, command, data, **options):
        if role == "lite":  # private Cursor negative cases use build, never a checker.
            return build(case, Path(command[2]), True)[:3]
        code, out, err = execute(case, role, command, data, **options)
        if role == "reference" and not case["failures"]:
            try:
                case["_wire"] = wire(m.decode_events(out, data))
            except ValueError:
                pass  # conformance.compare records the decoder error.
        if role == "lexer" and "_wire" in case:
            if diff := difference(case.pop("_wire"), out):
                case["first_byte"] = diff
                case["failures"].append(f"raw event encoding differs at byte {diff['offset']}")
        return code, out, err

    def build(case, path, rejected):
        inputs = {path.name: path.read_bytes()}
        if path.stem in ("lookahead", "private"):
            inputs["scanner.lite"] = (path.parent / "scanner.lite").read_bytes()
        code, out, err, exe = compile_probe(case["name"], inputs, rejected)
        case["build"] = dict(exit=code, stdout=m.packed(out), stderr=m.packed(err), exe=str(exe))
        return code, out, err, exe

    def probe(rows, _, work, name, source):
        path = work / (name + ".lite")
        path.write_bytes(source)
        case = m.new_case(rows, "build-" + name, b"")
        case["source"] = source.decode()
        code, _, _, exe = build(case, path, False)
        if code or not exe or not exe.is_file():
            case["failures"].append(f"probe build failed (exit {code})")
            return None
        return exe

    original_io = m.io_case

    def io_case(rows, name, exe, data, expected, *, out=b"", err=b"", **options):
        original_io(rows, name, exe, data, expected, out=out, err=err, **options)
        row = rows[-1]
        row["expected_stdout"] = m.packed(out)
        if err is m.ONE_DIAGNOSTIC:
            # Win32 ERROR_BROKEN_PIPE / ERROR_NO_DATA, or the exact input cap.
            allowed = (["stdout 109\n", "stdout 232\n"] if name.startswith("lexer-closed-")
                       else [f"input limit {m.LIMIT}\n"])
            row["expected_stderr"] = allowed
            if row["probe"].get("stderr") not in allowed:
                row["failures"].append("unexpected I/O diagnostic")
        elif err is not None:
            row["expected_stderr"] = m.packed(err)

    m.io_case = io_case
    m.compare, m.execute, m.build_probe = collect, traced, probe
    with gzip.open(archive, "xt", encoding="ascii", newline="\n", compresslevel=3) as log:
        m.check_lexers([], args)
        now = {"selfhost/" + p.relative_to(project).as_posix(): p.read_bytes()
               for p in (project / "src").rglob("*.lite")}
        now.update({"std/" + p.name: p.read_bytes() for p in std.glob("*.lite")})
        now.update({p: (ROOT / p).read_bytes() for p in m.SOURCES if p.startswith("examples/")})
        for name in sorted(now.keys() | old.keys()):
            if name in now and old.get(name) == now[name]:
                test(name, now[name], None, False, False, ["historical", "current"])
            else:
                for source, group in [(now, "current"), (old, "historical")]:
                    if name in source:
                        test(name, source[name], None, False, False, [group])
        # Cross the 16 KiB WriteJsonValue chunk with a supplementary scalar.
        text = "a" * 16382 + "💡"
        data, expected = m.sequence([("StringStart", '"'), ("Text", text + r"\n", text + "\n"),
                                     ("StringEnd", '"')])
        test("chunk", data, expected, False, False, ["extra"])
        if len(historic) != 928 or fingerprint(historic) != LEXICAL:
            raise ValueError(f"wrong lexical coverage: {len(historic)} {fingerprint(historic)}")
        if io_checks:
            work = folder / "io"
            work.mkdir()
            rows = []
            m.check_io(rows, args, work)
            m.check_cursor(rows, None, work, project / SCANNER)
            for row in rows:
                raw = row["stdin"]
                if isinstance(raw, str):
                    data = raw.encode()
                elif "hex" in raw:
                    data = bytes.fromhex(raw["hex"])
                else:
                    data = m.zlib.decompress(base64.b64decode(raw["zlib_base64"]))
                identity = key(row["name"], data, row["mode"] == "file", row["closed"],
                               row.get("source", "").encode())
                if identity in historic or identity in current:
                    raise ValueError(f"repeated I/O case: {row['name']}")
                historic.add(identity)
                current.add(identity)
                emit(row, ["historical", "current"])
    summary = dict(historical=len(historic), current=len(current), extra=len(extra),
                   distinct=len(historic | current | extra), fingerprint=fingerprint(historic),
                   failures=failures)
    (folder / "coverage.json").write_text(json.dumps(summary, indent=2), encoding="ascii")
    if any("timeout after" in f for _, reasons in failures for f in reasons):
        raise TimeoutError("corpus timeout, see coverage.json")
    if io_checks and (len(historic) != 959 or fingerprint(historic) != HISTORICAL):
        raise ValueError(f"wrong historical coverage: {len(historic)} {fingerprint(historic)}")
    return summary
