"""A26. Exercise the native CLI against hand-written semantic expectations."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import traceback

ROOT = Path(__file__).resolve().parents[1]
CASES = ROOT / "tests/v06/query"
LEXER = "src/cmd/lexer/main.lite"


def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def save(path, obj):
    path.write_text(json.dumps(obj, ensure_ascii=False, indent=2) + "\n",
                    encoding="utf-8", newline="\n")


def require(condition, detail):
    if not condition:
        raise AssertionError(detail)


def one(rows, **fields):
    matches = [item for item in rows if all(item.get(k) == v for k, v in fields.items())]
    require(len(matches) == 1, (fields, len(matches), rows))
    return matches[0]


def span(file, text):
    raw = text.encode("utf-8")
    start = file.read_bytes().index(raw)
    return start, start + len(raw)


def inputs(directory):
    return {p.relative_to(directory).as_posix(): digest(p) if p.is_file() else None
            for p in sorted(directory.rglob("*"))}


class Evidence:
    def __init__(self, native, out):
        self.native = native.resolve(strict=True)
        self.out = out
        self.calls = []
        self.pages = {}
        self.work = out / "inputs"
        self.work.mkdir()
        self.env = dict(os.environ, LITE_TOOLCHAIN=str(out / "unavailable"))
        self.ledger = {"native": str(self.native), "sha256": digest(self.native),
                       "tests": digest(Path(__file__)), "calls": self.calls,
                       "pages": self.pages, "status": "incomplete"}

    def invoke(self, label, args, expected):
        command = [str(self.native), *map(str, args)]
        name = f"{len(self.calls):03}-{label}"
        r = subprocess.run(command, capture_output=True, cwd=self.work, env=self.env, timeout=60)
        (self.out / f"{name}.stdout").write_bytes(r.stdout)
        (self.out / f"{name}.stderr").write_bytes(r.stderr)
        self.calls.append({"name": name, "command": command, "expected": expected,
                           "exit": r.returncode, "bytes": len(r.stdout)})
        require(r.returncode == expected, (label, command, expected, r.returncode,
                                           r.stdout[:500], r.stderr[:500]))
        return r

    def page(self, label, args, *, budget=4096, cursor=None, expected=0, reason=None):
        command = ["mir", *args, "--why", "--json", "--max-bytes", budget]
        if cursor is not None:
            command += ["--cursor", cursor]
        r = self.invoke(label, command, expected)
        raw = r.stdout
        require(len(raw) <= budget and raw.endswith(b"\n") and raw.count(b"\n") == 1
                and b"\r" not in raw and r.stderr == b"", (label, len(raw), raw, r.stderr))
        obj = json.loads(raw.decode("utf-8"))
        require(obj["version"] == 2 and obj["command"] == "mir" and
                obj["ok"] == (expected == 0), (label, obj))
        if reason:
            require(obj["resolution"] == "error" and obj["diagnostics"][0]["reason"] == reason
                    and "page" not in obj, (label, reason, obj))
        else:
            require(obj["read_only"] and obj["backend"] == "selfhost", obj)
        return obj

    def collect(self, label, args, budget=4096, expected=0):
        # Flatten the complete continuation sequence and compare to a fresh,
        # single-page request. Checking only totals misses duplicate rows.
        first = self.page(label, args, budget=budget, expected=expected)
        page = first
        rows, issues = [], []
        seen = set()
        summary = self.pages[label] = {"first_bytes": self.calls[-1]["bytes"], "pages": 0}
        while True:
            info = page["page"]
            summary["pages"] += 1
            start = len(rows) + len(issues)
            rows.extend(page["result"])
            issues.extend(page["diagnostics"])
            end = len(rows) + len(issues)
            require(info["start"] == start and info["returned"] == end - start
                    and info["omitted"] == info["total"] - info["returned"]
                    and info["total"] == first["page"]["total"]
                    and info["truncated"] == (end < info["total"])
                    and page["coverage"] == first["coverage"]
                    and page["snapshot"] == first["snapshot"], (label, info))
            if not info["truncated"]:
                require("next_cursor" not in info and end == info["total"], info)
                break
            token = info["next_cursor"]
            require(end > start and token and token not in seen, info)
            seen.add(token)
            page = self.page(label, args, budget=budget, cursor=token, expected=expected)
        if seen:
            full = self.page(label + "-full", args, budget=2**20, expected=expected)
            require(not full["page"]["truncated"] and rows == full["result"] and
                    issues == full["diagnostics"], (label, "pagination changed content", full))
        summary["rows"] = len(rows)
        summary["diagnostics"] = len(issues)
        return first, rows, issues


def lexer_checks(e):
    project = e.work / "lexer"
    manifest = project / "lite.toml"
    project.mkdir()
    shutil.copyfile(ROOT / "selfhost/lite.toml", manifest)
    for dep in ("src/cmd/lexer", "src/syntax/scanner"):
        shutil.copytree(ROOT / "selfhost" / dep, project / dep,
                        ignore=shutil.ignore_patterns(".lite", "*.exe"))
    source = project / LEXER
    original = inputs(project)
    common = ["--project", manifest, "--target", "lexer", "--file", LEXER, "--offset"]
    at, end = span(source, "value.ByteAt(pos)")
    args = [*common, at]
    first, rows, _ = e.collect("byte", args)
    focus = one(first["result"], kind="focus")
    require(focus["identity"]["function"] == "WriteJsonValue" and focus["stage"] == "concrete"
            and first["target"] == "lexer" and first["coverage"]["complete"], first)
    op = focus["operation"]
    require(op["callee"] == {"builtin": "ByteAt"} and op["op"] == "Invoke"
            and op["source"] == {"file": LEXER, "start": at, "end": end}, op)
    branch = one(first["result"], kind="predecessor", condition="pos < value.ByteLength")
    require(branch["yes"] == focus["block"] == branch["to"] != branch["no"]
            and branch["rule"] == "evaluate_selected_edge_only", branch)
    require(any(r["kind"] == "layout" and r["value"]["type"]["name"] == "byte"
                and r["value"]["size"] == 1 for r in rows), rows)
    write = "io.Write(string.From(move builder))"
    start = span(source, write)[0]
    page, _, _ = e.collect("write", [*common, start])
    focus = one(page["result"], kind="focus")
    op = focus["operation"]
    require(focus["expression"] == write and op["op"] == "TryCall"
            and op["callee"]["name"] == "Write" and op["ok"] != op["err"]
            and op["out"] is None and op["args"][0]["mode"] == "read", focus)
    left, right = span(source, "string.From(move builder)")
    for edge, key in (("failure", "err"), ("success", "ok")):
        release = one(page["result"], kind="edge_action", edge=edge, op="Release")
        require(release["local"] == op["args"][0]["place"]["local"] and
                release["cleanup_by"] == "caller" and release["type"] == "string"
                and release["block"] == op[key] and release["origin"] ==
                {"file": LEXER, "start": left, "end": right}, release)
    require(any(r.get("edge") == "failure" and r.get("term", {}).get("op") == "Throw"
                for r in page["result"]), page)
    require(inputs(project) == original, "read-only query modified lexer input")
    token = first["page"]["next_cursor"]
    for label, changed in (("different-position", [*common, start]),
                           ("different-options", [*args, "--mir-opt", "off"])):
        e.page(label, changed, cursor=token, expected=2, reason="invalid_cursor")
    e.page("different-budget", args, budget=4095, cursor=token, expected=2, reason="invalid_cursor")
    for i, bad in enumerate((token + "f", "0.foo", "2147483648.abc", "9" * 32, "☃")):
        e.page(f"bad-token-{i}", args, cursor=bad, expected=2, reason="invalid_cursor")
    for label, file in (("dependency", project / "src/syntax/scanner/scan.lite"),
                        ("manifest", manifest)):
        previous = file.read_bytes()
        stamp = file.stat()
        changed = previous.replace(b"0123456789abcdef", b"0123456789abcdeF", 1)
        if label == "manifest":
            changed = previous.replace(b'"compiler"', b'"compilex"', 1)
        if changed == previous:
            # Keep source semantics, length and timestamp. Byte identity still changes.
            changed = previous.replace(b"    ", b"\t   ", 1)
        require(previous != changed and len(previous) == len(changed), label)
        (e.out / f"changed-{label}.txt").write_bytes(changed)
        try:
            file.write_bytes(changed)
            os.utime(file, ns=(stamp.st_atime_ns, stamp.st_mtime_ns))
            e.page(label, args, cursor=token, expected=2, reason="invalid_cursor")
        finally:
            file.write_bytes(previous)
    require(inputs(project) == original, "failed to restore test copy")


def local_checks(e):
    case = e.work / "项目 🙂"
    case.mkdir()
    src = case / "样例.lite"
    src.write_bytes((CASES / "flow.lite").read_text(encoding="utf-8").replace("\n", "\r\n").encode())
    broken = case / "broken.lite"
    shutil.copyfile(CASES / "blocked.lite", broken)
    before = inputs(case)
    args = [src, "--offset", span(src, "Step(n)?")[0]]
    first, rows, _ = e.collect("reserve", args)
    loan = one(rows, kind="reservation")["operation"]["loan"]
    for edge, op in (("failure", "Cancel"), ("success", "Activate")):
        require(one(rows, kind="edge_action", edge=edge, op=op)["loan"] == loan, rows)
    require(any(r.get("operation", {}).get("callee", {}).get("builtin") == "Add"
                for r in rows), rows)
    require(first["inputs"][0]["fingerprint"] == digest(src), first)
    call = [src, "--offset", span(src, "read(n)?")[0]]
    _, rows, _ = e.collect("pending", call)
    release = one(rows, kind="edge_action", edge="failure", op="Release")
    require(release["expression"] == "move b" and release["type"] == "ListBuilder<int>"
            and release["cleanup_by"] == "caller", release)
    require(not any(r.get("edge") == "success" and r.get("local") == release["local"]
                    and r.get("op") == "Release" for r in rows), rows)
    abi = one(rows, kind="callback")["abi"]
    require(abi["env"] and [p["role"] for p in abi["params"]] == ["out", "error", "env", "arg"], abi)
    q = e.page("question-mark", [src, "--offset", span(src, "Step(n)?")[1] - 1])
    require(one(q["result"], kind="focus")["operation"]["op"] == "TryCall", q)
    _, rows, _ = e.collect("roots", [src, "--offset", span(src, "shared Cell(10)")[0]])
    alloc = one(rows, kind="focus")["operation"]
    slot = alloc["out"]["local"]
    require(alloc["op"] == "Allocate" and any(r.get("operation", {}).get("op") == "Root"
            and r["operation"]["args"][0]["place"]["local"] == slot for r in rows), rows)
    _, rows, _ = e.collect("instances", [src, "--offset", span(src, "return x; }")[0]])
    identities = [r["identity"] for r in rows if r["kind"] == "focus"]
    require(len({r["instance"] for r in identities}) == 2 and
            sorted(r["type_arguments"][0]["name"] for r in identities) == ["int", "string"], identities)

    # The budget includes the LF and counts UTF-8, not string length.
    minimum = e.page("small", args, budget=256, expected=2, reason="budget_too_small")["required_bytes"]
    e.page("one-short", args, budget=minimum - 1, expected=2, reason="budget_too_small")
    exact = e.page("exact", args, budget=minimum)
    require(exact["page"]["returned"] == 1 and e.calls[-1]["bytes"] == minimum, exact)
    tiny = e.invoke("tiny", ["mir", *args, "--why", "--json", "--max-bytes", 1], 2)
    require(tiny.stdout == b"" and f"required_bytes={minimum}".encode() in tiny.stderr, tiny)
    e.page("mid-scalar", [src, "--offset", span(src, "🙂")[0] + 1],
           expected=2, reason="invalid_offset")
    empty = e.page("whitespace", [src, "--offset", span(src, " = Take")[0]], expected=1)
    require(empty["selected"] is None and not empty["result"], empty)
    e.invoke("old-version", ["mir", *args, "--why", "--json", "--json-version", "1"], 2)

    # A bad, uncalled body blocks generation but leaves known facts in Main.
    bad = span(broken, "b.Count")[0]
    moved = span(broken, "move b")[1] - 1
    page, rows, issues = e.collect("blocked", [broken, "--offset", bad], expected=1)
    require(page["coverage"]["mir"] == "blocked" and not page["coverage"]["complete"]
            and not any(r["kind"] == "focus" for r in rows), page)
    diag = one(issues, code="E0205")
    require(diag["primary"]["start"] == bad and diag["primary"]["end"] == bad + 1
            and diag["related"][0]["start"] == moved and diag["related"][0]["end"] == moved + 1, diag)
    require(one(rows, kind="declaration")["type"]["name"] == "ListBuilder<int>" and
            one(rows, kind="expression", role="receiver")["status"] == "error" and
            any(r.get("status") == "blocked" for r in rows), rows)
    _, known, _ = e.collect("independent", [broken, "--offset", span(broken, "6 * 7")[0]], expected=1)
    require(any(r.get("status") == "known" and r["type"] == "int" for r in known), known)
    require(inputs(case) == before, "read-only queries changed input tree")

    # The final whole graph comes from a separate, explicit build request.
    build = e.invoke("emit", ["build", src, "--emit", "mir", "--json", "--json-version", "2"], 0)
    report = json.loads(build.stdout)
    require(report["ok"] and report["output"] == report["artifacts"]["mir"], report)
    artifact = Path(report["output"])
    dump = json.loads(artifact.read_bytes())
    require(dump["version"] == 2 and dump["command"] == "emit_mir" and dump["layouts"]
            and dump["callbacks"] and dump["instances"] and dump["bodies"], dump.keys())
    for body in dump["bodies"]:
        blocks = {b["block"]: b for b in body["blocks"]}
        require(body["entry"] in blocks and body["stage"] == "concrete", body)
        instructions = []
        for b in blocks.values():
            term = b["term"]
            require(term["op"] != "Open", term)
            instructions.extend(range(b["first"], b["end"]))
            for name in ["yes", "no", "ok", "err", "target"]:
                if name in term:
                    require(term[name] in blocks, term)
            for arm in term.get("arms", []):
                require(arm["target"] in blocks, arm)
        require(sorted(instructions) == list(range(len(body["code"]))), body)
    focus = one(first["result"], kind="focus")
    body = one(dump["bodies"], instance=focus["identity"]["instance"])
    term = one(body["blocks"], block=focus["block"])["term"]
    require(term == focus["operation"], (term, focus))
    e.ledger["artifact"] = {"path": str(artifact), "bytes": artifact.stat().st_size,
                            "sha256": digest(artifact), "bodies": len(dump["bodies"])}


def pagination_checks(e):
    case = e.work / "paging"
    case.mkdir()
    source = case / "long.lite"
    source.write_bytes(b'int Main() { print("' + b'x' * 6000 + b'"); return 42; }\n')
    invalid = case / "invalid.lite"
    invalid.write_bytes(b"// \xff\nint Main() { return 42; }\n")
    errors = case / "errors.lite"
    errors.write_bytes(("".join(f"int Wrong{i}() {{ return true; }}\n" for i in range(30))
                        + "int Main() { return 42; }\n").encode())
    folded = case / "compare.lite"
    folded.write_bytes(b"int Main() { if (1 < 2) { return 42; } return 0; }\n")
    before = inputs(case)
    args = [source, "--offset", span(source, "print")[0]]
    page = e.page("before-large-item", args)
    require(page["page"]["truncated"] and page["page"]["returned"] > 0, page)
    failure = e.page("large-item", args, cursor=page["page"]["next_cursor"],
                     expected=2, reason="budget_too_small")
    require(failure["required_bytes"] > 6000, failure)
    retry = e.page("retry", args, budget=16384)
    require(not retry["page"]["truncated"] and
            any(r.get("operation", {}).get("value") == "x" * 6000 for r in retry["result"]), retry)
    invalid_page = e.page("invalid-source", [invalid, "--offset", 3], expected=1)
    require(invalid_page["snapshot"] is None and invalid_page["inputs"][0]["fingerprint"] is None
            and invalid_page["selected"] == {"file": invalid.name, "start": 3, "end": 4}
            and any(d["code"] == "E0000" for d in invalid_page["diagnostics"]), invalid_page)
    args = [errors, "--offset", span(errors, "42")[0]]
    page, facts, issues = e.collect("many-errors", args, budget=1536, expected=1)
    require(page["page"]["truncated"] and not page["coverage"]["complete"]
            and page["coverage"]["diagnostics_total"] == len(issues) == 30
            and len({d["primary"]["start"] for d in issues}) == 30
            and any(r.get("status") == "known" for r in facts), page)
    for option, op in (("on", "Integer"), ("off", "Binary")):
        args = [folded, "--offset", span(folded, "<")[0], "--mir-opt", option]
        page = e.page(f"fold-{option}", args)
        selected = one(page["result"], kind="focus")["operation"]
        require(selected["op"] == op, selected)
        if option == "on":
            require(selected["role"] == "fold_integer_comparison:<" and selected["value"] == 1, selected)
    require(inputs(case) == before, "pagination modified inputs")


def main():
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("--native", type=Path, default=ROOT / "selfhost/.lite/native/native.exe")
    cli.add_argument("--out", type=Path, default=ROOT / "target/v06/query")
    args = cli.parse_args()
    args.out.mkdir(parents=True, exist_ok=True)
    run = Path(tempfile.mkdtemp(prefix="run-", dir=args.out)).resolve()
    print(run, flush=True)
    evidence = Evidence(args.native, run)
    try:
        lexer_checks(evidence)
        local_checks(evidence)
        pagination_checks(evidence)
        require(digest(evidence.native) == evidence.ledger["sha256"], "native changed during test")
        evidence.ledger["status"] = "passed"
    except Exception:
        evidence.ledger["status"] = "failed"
        (run / "first-difference.txt").write_text(traceback.format_exc(), encoding="utf-8")
        raise
    finally:
        evidence.ledger["files"] = inputs(evidence.work)
        save(run / "evidence.json", evidence.ledger)
    print(f"{len(evidence.calls)} commands passed", evidence.pages)


if __name__ == "__main__":
    main()
