"""Old clients are read exclusively from the authenticated tag subset."""
from dataclasses import dataclass
import runpy

from evidence import B0, TARGETS, decode, digest, lines, require, same
from facts import inventory_cases


@dataclass
class Case:
    key: str
    tool: str
    args: list
    stdin: bytes
    source: bytes | None
    exit: int
    expected: object = None
    stderr: bytes = b""

    def plan(self, programs):
        return dict(key=self.key, program=self.tool, binary=programs[self.tool],
                    args=self.args, stdin=digest(self.stdin), exit=self.exit,
                    source=None if self.source is None else digest(self.source),
                    expected_stderr=digest(self.stderr))


def plan(root):
    for test in decode((root / "tests/corpus/lexer.json").read_bytes()):
        src = bytes.fromhex(test["hex"]) if "hex" in test else test["source"].encode()
        rows = []
        for kind, start, end, *extra in test["events"]:
            row = dict(kind=kind, start=start, end=end)
            if extra:
                row["code" if kind == "Error" else "value"] = extra[0]
            rows.append(row)
        yield Case("lex/" + test["name"], "lexer", [], src, None, int(kind == "Error"), rows)
    driver = runpy.run_path(str(root / "tools/parser_conformance.py"))
    for group in ("V2", "V3"):
        for case in driver[group]["cases"](driver["CORPUS"]):
            if case.name == "v2/borrow-on-method":
                case = driver["V3"]["method_projection"](driver["CORPUS"], case)
            yield Case("parse/" + case.name, "parser", [], case.data, None, case.exit, (driver, case))
    yield Case("missing", "resolver", ["main.lite"], b"",
               b"import absent;\nint Main() { return 42; }\n", 1)
    yield Case("api", "lite", ["api", "std/binary.lite", "--json"], b"", None, 0)
    for module in ("std.ascii", "std.io"):
        yield Case("embedded/" + module, "lite", ["api", module, "--no-gc", "--json"], b"", None, 0)
    yield Case("usage", "checker", ["--count-only", "--count-only"], b"", None, 2,
               stderr=b"checker: duplicate --count-only\n")
    nums = decode((root / "tests/v07/oracle/numeric.json").read_bytes())
    for test in nums["reject"]:
        src = ("int Main() { " + test[1] + " }\n").encode()
        for mode in ("v1", "v2", "checker", "native"):
            tool = mode if mode in ("checker", "native") else "lite"
            args = ["main.lite", "--no-gc"]
            if mode != "checker":
                args = ["build" if mode == "native" else "check", *args, "--json"]
                if mode != "v1":
                    args += ["--json-version", "2"]
                if mode == "native":
                    args += ["--no-cache", "--linker", "lld", "--profile", "dev"]
            yield Case("reject/" + mode + "/" + test[0], tool, args, b"", src, 1, test)
    for version in (1, 2):
        args = ["check", "main.lite", "--json"] + (["--json-version", "2"] if version == 2 else [])
        yield Case("accept/" + str(version), "lite", args, b"",
                   (root / "tests/v07/oracle/minimum.lite").read_bytes(), 0, version)
    for label, size in (("lexer", 2353), ("2048", None), ("4096", 3532), ("full", 45305)):
        opts = ["--target", "lexer"] if label == "lexer" else ["--all-targets"]
        args = ["rename", "--project", "selfhost/lite.toml", *opts, "--symbol",
                "syntax.scanner.Next", "--to", "Advance", "--json", "--json-version", "2"]
        if label.isdecimal():
            args += ["--max-bytes", label]
        yield Case("rename/" + label, "lite", args, b"", None, 0, size)
    for args in inventory_cases():
        yield Case(*args)


def reject(case, out):
    _, mode, name = case.key.split("/")
    _, _, code, start, end, reason, a, b = case.expected
    if mode == "checker":
        events = list(lines(out))
        last = events[-1]
        same(["Summary", 1, "check", "error", 1, False],
             [last[k] for k in ("event", "version", "phase", "status", "errors", "truncated")],
             "check summary")
        same(1, sum(row["event"] == "Summary" for row in events), "duplicate summary")
        diag, = [e for e in events if e["event"] == "Diagnostic"]
        loc = diag
    else:
        obj, = lines(out)
        same([1 if mode == "v1" else 2, False, False],
             [obj["version"], obj["ok"], obj.get("truncated", False)], "CLI status")
        diag, = obj["diagnostics"]
        loc = diag["primary"]
        if mode == "native":
            same(["source_error", "not_published", "selfhost", "", {}, []],
                 [obj[k] for k in ("status", "publication", "backend", "output", "artifacts", "phases")],
                 "published on rejection")
            require(not obj.get("commands") and not obj.get("sha256"), "codegen on rejection")
        else:
            same("type", diag["phase"], "diagnostic stage")
    if mode in ("checker", "native") and code.startswith("E03"):
        code, start, end = "E0007", a, b
    if mode == "v2" and reason == "integer_range":
        reason = "integer_overflow"
    if name == "byte":
        reason = "initializer_type_mismatch"
        require(any((r["file"], r["start"], r["end"]) == ("main.lite", 20, 24)
                    for r in diag["related"]), "lost annotation")
    same([code, "main.lite", start, end], [diag["code"], loc["file"], loc["start"], loc["end"]],
         "diagnostic position")
    if mode != "v1":
        same(reason, diag["message" if mode == "native" else "reason"], "diagnostic cause")
    require(not diag.get("fixes"), "unsafe fix")


def rename(case, out, root, baseline):
    label = case.key.split("/")[1]
    obj, = lines(out)
    result, page, coverage = obj["result"], obj["page"], obj["coverage"]
    one = label == "lexer"
    ts = ["lexer"] if one else TARGETS
    total = 2 if one else 8
    shown = 2 if label == "2048" else total
    full = label in ("lexer", "full")
    same([True, 2, "rename", [], ts, ts, "target" if one else "project", True, 0],
         [obj["ok"], obj["version"], obj["command"], obj["diagnostics"], obj["targets"],
          coverage["targets"], coverage["scope"], coverage["complete"], coverage["blocked_total"]],
         "selection")
    same([0, shown, total, total - shown, shown < total, shown < total],
         [page["start"], page["returned"], page["total"], page["omitted"], page["truncated"],
          bool(page.get("next_cursor"))], "page")
    if label.isdecimal():
        require(len(out) <= int(label), "budget includes LF")
    if baseline and case.expected:
        same(case.expected, len(out), "B0 bytes")
    blockers = ([dict(reason="unselected_targets", targets=[t for t in TARGETS if t != "lexer"])]
                if one else [])
    blockers.append(dict(reason="public_confirmation_required", option="--allow-public"))
    same([False, "unverified", blockers, ts, full, full],
         [result["applied"], result["external_callers"], result["apply_blocked"],
          result["affected_targets"], "changeset" in result, "plan_id" in result], "write protection")
    if full:
        change = result["changeset"]
        require(result["plan_id"] and change["base_snapshot"] == obj["snapshot"], "stale plan")
        edits = []
        for group in change["files"]:
            f = group["file"]
            same("sha256:" + digest((root / "selfhost" / f).read_bytes()),
                 group["original_fingerprint"], "source identity")
            edits.extend(dict(edit, file=f) for edit in group["edits"])
    else:
        edits = result["edits"]
    positions = B0["rename"]
    if one:
        positions = [positions[2], positions[-1]]
    same([dict(file=f, start=i, end=i+4, group="rename", replacement="Advance")
          for f, i in positions[:shown]], edits, "edits")


def embedded(module, obj, baseline):
    # tests/v02/modules.rs, including stream and error obligations.
    same([True, 1, module, []], [obj["ok"], obj["version"], obj["file"], obj["diagnostics"]], module)
    if baseline:
        same("0.7.0", obj["stdlib_version"], "embedded version")
    if module == "std.io":
        functions = {"ReadStdinUtf8": "stdin", "Write": "stdout", "WriteLine": "stdout",
                     "FlushStdout": "stdout", "WriteErrorLine": "stderr"}
        for enum, values in (("InputError", ["InvalidUtf8", "IoError", "TooLarge"]),
                             ("OutputError", ["Stdout", "Stderr"])):
            item, = [v for v in obj["enums"] if v["name"] == enum]
            same(sorted(values), sorted(v["name"] for v in item["variants"]), enum)
    else:
        functions = dict.fromkeys(["IsDigit", "IsHexDigit", "IsLetter", "IsWhitespace"])
    same(sorted(functions), sorted(f["name"] for f in obj["functions"]), "embedded functions")
    for fn in obj["functions"]:
        name = fn["name"]
        stream = functions[name]
        if stream:
            throws = "io.InputError" if stream == "stdin" else "io.OutputError"
            returns = "string" if stream == "stdin" else "void"
            params = [] if name in ("ReadStdinUtf8", "FlushStdout") else [["string", "read"]]
        else:
            params, throws, returns = [["byte", "read"]], None, "bool"
        same([module, params, throws, returns, [stream] if stream else [], False, []],
             [fn["module"], [[p["type"], p["mode"]] for p in fn["params"]], fn["throws"],
              fn["return_type"], fn["io"], fn["requires_gc"], fn["conditional_effects"]], name)


def check(case, out, root, baseline):
    family = case.key.split("/")[0]
    if family == "lex":
        actual = list(lines(out))
        same(len(case.expected), len(actual), "lexer event count")
        for i, (want, got) in enumerate(zip(case.expected, actual)):
            same(want, got, f"lexer event {i}")
    elif family == "parse":
        driver, old = case.expected
        require(out.endswith(b"\n"), "missing LF")
        driver["validate"](old, out, driver["Result"](), 3)
    elif family == "missing":
        rows = list(lines(out))
        diag, = [e for e in rows if e["event"] == "Diagnostic"]
        imp, = [e for e in rows if e["event"] == "Import"]
        same(["missing", "absent", "E0601", "main.lite", 7, 13, "Summary", "names", 1, "error", 1, False],
             [imp["state"], imp["path"], diag["code"], diag["file"], diag["start"], diag["end"],
              *[rows[-1][k] for k in ("event", "phase", "version", "status", "errors", "truncated")]],
             "missing input")
    elif family == "usage":
        require(not out, "partial data on usage error")
    elif family == "embedded":
        obj, = lines(out)
        embedded(case.args[1], obj, baseline)
    elif family == "api":
        obj, = lines(out)
        fn, = [f for f in obj["functions"] if f["name"] == "ReadU16LE"]
        same([1, True, [], "int", "BinaryError", True, False, [], [],
              [["data", "ListView<byte>", "read"], ["offset", "int", "read"]]],
             [obj["version"], obj["ok"], obj["diagnostics"], fn["return_type"], fn["throws"],
              fn["public"], fn["requires_gc"], fn["io"], fn["effects"],
              [[p["name"], p["type"], p["mode"]] for p in fn["params"]]], "ReadU16LE")
    elif family == "reject":
        reject(case, out)
    elif family == "accept":
        obj, = lines(out)
        same([case.expected, True, []], [obj["version"], obj["ok"], obj["diagnostics"]], "minimum")
    elif family == "rename":
        rename(case, out, root, baseline)
    else:
        require(family in B0["work"], "unknown case")
