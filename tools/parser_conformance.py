"""Compare independent parsers against the handwritten v3 contract or replay v1/v2."""

import argparse
import base64
from collections import Counter
from concurrent.futures import ThreadPoolExecutor
from contextlib import ExitStack
from dataclasses import dataclass, field
import errno
import hashlib
import itertools
import json
import os
from pathlib import Path
import re
import runpy
import subprocess
import sys
import time
import zlib

ROOT = Path(__file__).resolve().parents[1]
CORPUS = runpy.run_path(str(ROOT / "tests/v03_protocol/parser_cases.py"))
V2 = runpy.run_path(str(ROOT / "tests/v03_protocol/parser_v2_cases.py"))
V3 = runpy.run_path(str(ROOT / "tests/v03_protocol/parser_v3_cases.py"))
FROZEN = ROOT / "tests/fixtures/v04"
Case = CORPUS["Case"]
MIB = 1 << 20
MAX_EVENTS = 200_000
MAX_OUTPUT = 32 * MIB
MAX_STDERR = 64 * 1024

# Transcribed from tests/v03_protocol/nodes*.txt. Each slot is
# role:category with an optional ?, * or +. No sorting or implicit empty children.
EXPR = set("""Name Integer Boolean Byte Char String Null Interpolate Unary Binary Call Member
OptionalMember Propagate Shared With List Collection Index Slice BlockExpr MatchExpr ErrorExpr Lambda""".split())
COLLECTIONS = {"Dictionary", "DictionaryBuilder", "Set", "SetBuilder"}
V2_KINDS = {"Interface", "Constraint", "Collection", "Pair", "Spread"}
V3_KINDS = {"Lambda", "LambdaParam", "Capture", "FunctionType", "FunctionArg"}
GROUPS = {
    "import": {"Import", "ErrorDecl"},
    "parameter": {"Parameter", "ErrorType"},
    "decl": set("TypeDecl EnumDecl Function Interface ErrorDecl".split()),
    "member": set("Field Constructor Function ErrorDecl".split()),
    "type": {"Type", "OptionalType", "ErrorType", "FunctionType"},
    "stmt": set("""Block Bind Destructure Assign ExprStmt Return Throw Yield If While Foreach
                   Break Continue MatchStmt ErrorStmt""".split()),
    "expr": EXPR,
    "item": EXPR | {"Spread"},
    "endpoint": EXPR | {"FromEnd"},
    "branch": {"Block", "If"},
    "body": EXPR | {"Block"},
}
SHAPES = {
    "File": "import:import* decl:decl*",
    "Import": "alias:Name?",
    "Interface": "name:Name member:Function*",
    "TypeDecl": "name:Name type_param:Name* implements:Name* constraint:Constraint* member:member*",
    "EnumDecl": "name:Name type_param:Name* constraint:Constraint* variant:Variant*",
    "Variant": "name:Name payload:type?",
    "Field": "type:type name:Name",
    "Function": "return:type name:Name type_param:Name* param:parameter* throws:type? constraint:Constraint* body:Block?",
    "Constraint": "parameter:Name bound:Name+",
    "Parameter": "type:type name:Name",
    "Type": "arg:type*", "OptionalType": "inner:type",
    "FunctionType": "param:FunctionArg* return:type throws:type?",
    "FunctionArg": "type:type",
    "Lambda": "capture:Capture* param:LambdaParam* body:body",
    "Capture": "name:Name", "LambdaParam": "name:Name",
    "Block": "stmt:stmt*", "BlockExpr": "stmt:stmt*",
    "Bind": "name:Name value:expr",
    "Destructure": "type:type field:FieldBind* value:expr",
    "FieldBind": "name:Name binding:Name",
    "Assign": "target:expr value:expr", "ExprStmt": "value:expr",
    "Return": "value:expr?", "Throw": "value:expr", "Yield": "value:expr",
    "If": "binding:Name? condition:expr then:Block else:branch?",
    "While": "condition:expr body:Block", "Foreach": "binding:Name source:expr body:Block",
    "MatchStmt": "subject:expr arm:Arm*", "MatchExpr": "subject:expr arm:Arm*",
    "Arm": "pattern:Pattern binding:Name? body:body",
    "Pattern": "arg:type*", "Name": "arg:type*", "Interpolate": "part:expr*",
    "Unary": "operand:expr", "Binary": "left:expr right:expr",
    "Call": "target:expr arg:Argument*", "Argument": "value:expr",
    "Member": "target:expr name:Name", "OptionalMember": "target:expr name:Name",
    "Propagate": "target:expr mapping:Name?", "Shared": "type:type arg:Argument*",
    "With": "target:expr field:FieldUpdate*", "FieldUpdate": "name:Name value:expr",
    "List": "item:item*", "Collection": "type_arg:type* item:item*",
    "Pair": "key:expr value:expr", "Spread": "value:expr",
    "Index": "target:expr index:endpoint",
    "Slice": "target:expr start:endpoint? end:endpoint?", "FromEnd": "value:expr",
    **dict.fromkeys("""Constructor Break Continue Integer Boolean Byte Char String Null
                      ErrorExpr ErrorStmt ErrorDecl ErrorType""".split(), ""),
}
V3_SHAPES = {"Bind": "name:Name annotation:type? value:expr",
             "Interface": "name:Name type_param:Name* constraint:Constraint* member:Function*"}
FLAGS = {"TypeDecl": ["pub", "key", "unique", "mutable"], "EnumDecl": ["pub", "key"],
         "Interface": ["pub"],
         "Constructor": ["pub"], "Function": ["pub", "mut"], "Field": ["pub", "mut"]}
OPS = {"Bind": ["let", "var"], "Assign": ["=", "+=", "-="], "Unary": ["!", "-", "move"],
       "Binary": "+ - * / % == != < > <= >= && || ??".split()}


def check(condition, reason):
    if not condition:
        raise ValueError(reason)


def unique(pairs):
    result = dict(pairs)
    check(len(result) == len(pairs), "duplicate JSON key")
    return result


def invalid_number(value):
    raise ValueError("expected integers, got " + value[:40])


def span(item, data, *, utf8=True):
    start, end = item["start"], item["end"]
    check(type(start) is type(end) is int and 0 <= start <= end <= len(data), "invalid byte range")
    if utf8:
        for i in (start, end):
            check(i == len(data) or data[i] & 0xC0 != 0x80, "range splits a UTF-8 scalar")
    return start, end


def path_tokens(raw):
    """Read only declaration names and punctuation. Ignore dots and names in comments."""
    return re.findall(rb"\w+|->|=>|[^\s\w]", re.sub(rb"//[^\r\n]*", b" ", raw))


def properties(item, data, version):
    kind = item["kind"]
    check(kind in SHAPES and isinstance(item["role"], str), "unknown kind or invalid role")
    check(version >= 3 or kind not in V3_KINDS, "v3 syntax in a legacy stream")
    if version == 1:
        check(kind not in V2_KINDS and item["role"] not in ("alias", "implements")
              and "key" not in item.get("flags", []) and item.get("mode") != "borrow",
              "v2 syntax in a v1 event stream")
    children = item["children"]
    check(type(children) is int and 0 <= children < MAX_EVENTS, "invalid child count")
    keys = {"event", "kind", "role", "start", "end", "children"}
    start, end = span(item, data)
    # A missing read argument spans just its ErrorExpr. A mode keyword
    # (mut/move) or any non-error expression still needs original bytes.
    gap = kind in ("Argument", "FunctionArg") and item.get("mode") == "read"
    check(start < end or gap or kind == "File" or kind.startswith("Error"), "empty non-error node")
    if kind in FLAGS:
        flags = item.get("flags", [])
        check(isinstance(flags, list) and flags == [f for f in FLAGS[kind] if f in flags],
              "bad flags or flag order")
        if flags:
            keys.add("flags")
        if kind == "Constructor":
            check(flags == ["pub"], "constructor must be public")
    elif kind in OPS:
        keys.add("op")
        check(item["op"] in OPS[kind], "bad operator")
    elif kind == "FunctionType":
        keys.add("mode")
        check(item["mode"] in ("plain", "borrow", "borrow_mut"), "bad function mode")
    elif kind in ("Argument", "Parameter", "FunctionArg", "LambdaParam", "Capture"):
        keys.add("mode")
        modes = ("read", "mut") if kind == "Capture" else ("read", "move", "mut")
        check(item["mode"] in modes, "bad mode")
    elif kind in ("Type", "Name", "Integer", "Import", "Pattern", "Collection"):
        keys.add("text")
        text = item["text"]
        check(isinstance(text, str) and text, "missing spelling")
        if kind == "Integer":
            check(re.fullmatch("[0-9]+", text) and text.encode() in data[start:end], "bad decimal")
        elif kind == "Collection":
            check(text in COLLECTIONS and text.encode() in data[start:end], "bad collection name")
        else:
            check(re.fullmatch(r"[A-Za-z_]\w*(?:\.[A-Za-z_]\w*)*", text, re.ASCII), "bad path")
            if kind == "Name" and item["role"] in ("alias", "implements", "parameter", "bound", "type_param"):
                raw = data[start:end]
                expected = path_tokens(text.encode())
                check(len(expected) == 1 or item["role"] in ("implements", "bound"), "expected simple name")
                if "mode" in item:
                    keys.add("mode")
                    check(item["role"] == "type_param" and item["mode"] == "borrow", "invalid borrowed parameter")
                    expected.insert(0, b"borrow")
                if children:
                    check(version >= 3 and item["role"] in ("implements", "bound"),
                          "unexpected name arguments")
                else:
                    check(raw.startswith(expected[0]) and raw.endswith(expected[-1])
                          and path_tokens(raw) == expected, "name spelling differs from byte span")
            elif kind == "Name" and "." not in text:
                check(text.encode() in data[start:end], "name outside span")
    elif kind in ("Boolean", "String", "Byte", "Char"):
        keys.add("value")
        value = item["value"]
        if kind == "String":
            check(isinstance(value, str), "bad string")
            value.encode("utf-8")
        elif kind == "Boolean":
            check(type(value) is bool, "bad boolean")
        else:
            limit = 255 if kind == "Byte" else 0x10FFFF
            check(type(value) is int and 0 <= value <= limit and not 0xD800 <= value <= 0xDFFF,
                  "bad byte or scalar")
    elif kind.startswith("Error"):
        keys.add("code")
        check(item["code"] == "E0005", "unexpected recovery node code")
    check(item.keys() == keys, "wrong node fields")


def check_v3_spans(node, children, context, data):
    kind = node["kind"]
    start, end = node["start"], node["end"]
    if kind in ("FunctionArg", "LambdaParam", "Capture"):
        child, = children
        mode = node["mode"]
        prefix = [] if mode == "read" else [mode.encode()]
        check(end == child["end"] and path_tokens(data[start:child["start"]]) == prefix
              and (start == child["start"] if not prefix else data.startswith(prefix[0], start)),
              "mode and binding span disagree")
        if kind != "FunctionArg":
            check(not child["children"] and data[child["start"]:end] == child["text"].encode(),
                  "invalid Lambda binding name")
    elif kind == "FunctionType":
        prefix = {"plain": [], "borrow": [b"borrow"], "borrow_mut": [b"borrow", b"mut"]}[node["mode"]]
        head = [*prefix, b"fn", b"("]
        check(data.startswith(head[0], start) and children[-1]["end"] == end, "function type mode or span")
        previous = start
        for child in children:
            tokens = path_tokens(data[previous:child["start"]])
            if child["role"] == "return":
                # A right parenthesis can be virtual during recovery.
                head = head if previous == start else []
                check(tokens in (head + [b")", b"->"], head + [b"->"]),
                      "function type header or arrow")
            elif child["role"] == "throws":
                check(tokens == [b"throws"], "missing throws")
            else:
                check(tokens == head, "function argument separator or mode")
                head = [b","]
            previous = child["end"]
    elif kind == "Lambda":
        body = children[-1]
        header = path_tokens(data[start:body["start"]])
        # Grouping parentheses around the entire expression extend both ends.
        suffix = path_tokens(data[body["end"]:end])
        check(suffix == [b")"] * len(suffix) and header[:len(suffix)] == [b"("] * len(suffix),
              "Lambda body extent")
        parts = {"capture": [], "param": []}
        for child in children[:-1]:
            dest = parts[child["role"]]
            if dest:
                dest.append(b",")
            dest.extend(path_tokens(data[child["start"]:child["end"]]))
        captures, params = parts["capture"], parts["param"]
        prefix = [b"[", *captures, b"]"] if captures else []
        heads = [[*prefix, b"(", *params, b")", b"=>"]]
        if len(params) == 1:
            heads.append([*prefix, *params, b"=>"])
        check(header[len(suffix):] in heads, "Lambda parameter or capture list differs from source")
    elif kind == "Bind":
        name, next_child = children[:2]
        gap = path_tokens(data[name["end"]:next_child["start"]])
        check((b":" in gap) == (next_child["role"] == "annotation"),
              "binding annotation differs from source")
    elif kind == "Name" and (node["role"] in ("implements", "bound") or
                             (node["role"] == "name" and context == "Member")):
        expected = path_tokens(node["text"].encode())
        check(data.startswith(expected[0], start), "name start")
        if children:
            check(path_tokens(data[start:children[0]["start"]]) == [*expected, b"<"]
                  and path_tokens(data[children[-1]["end"]:end]) == [b">"] and data[end-1:end] == b">",
                  "generic name spelling or extent")
            for left, right in zip(children, children[1:]):
                check(path_tokens(data[left["end"]:right["start"]]) == [b","], "type argument separator")
        else:
            check(path_tokens(data[start:end]) == expected, "name spelling or missing type arguments")


def shape(node, positions, context, result, data, version):
    parent = node["kind"]
    children = [result.events[i] for i in positions]
    if parent == "Function" and context == "Interface":
        check("pub" not in node.get("flags", []) and all(c["role"] != "body" for c in children),
              "interface method must be a signature without a pub flag")
    if parent == "Import":
        raw = data[node["start"]:node["end"]]
        expected = [b"import", *path_tokens(node["text"].encode())]
        if children:
            expected.extend([b"as", children[0]["text"].encode()])
        # A missing semicolon is a virtual token and outside the source span.
        check(path_tokens(raw.removesuffix(b";")) == expected, "import path or alias differs from source")
    if parent == "Constraint":
        check(data.startswith(b"where", node["start"]) and children and node["end"] == children[-1]["end"],
              "wrong constraint span")
    i = 0
    shape_spec = V3_SHAPES.get(parent, SHAPES[parent]) if version >= 3 else SHAPES[parent]
    for slot in shape_spec.split():
        role, category = slot.rstrip("*?+").split(":")
        allowed = GROUPS.get(category, {category})
        if version >= 3 and parent == "Interface" and role == "member":
            allowed = {"Function", "ErrorDecl"}
        if version >= 3 and parent in ("MatchStmt", "MatchExpr") and role == "arm":
            allowed = {"Arm", "ErrorStmt" if parent == "MatchStmt" else "ErrorExpr"}
        if parent == "Arm" and role == "body":
            allowed = {"Block"} if context == "MatchStmt" else EXPR
        if parent == "Collection" and role == "item" and node["text"].startswith("Dictionary"):
            allowed = {"Pair", "Spread", "ErrorExpr"}
        if i == len(children) or children[i]["role"] != role:
            if i < len(positions):
                result.index = positions[i]
            check(slot.endswith(("?", "*")), f"{parent} missing {role}")
            continue
        while i < len(children) and children[i]["role"] == role:
            result.index = positions[i]
            check(children[i]["kind"] in allowed, f"{parent} invalid {role} kind")
            if children[i]["kind"] == "Name" and children[i].get("mode") == "borrow":
                check(parent == "Function" and (context == "File" or version >= 3 and context in ("TypeDecl", "Interface")),
                      "borrow outside a function or concrete method")
            i += 1
            if not slot.endswith(("*", "+")):
                break
    if i < len(positions):
        result.index = positions[i]
        raise ValueError(f"{parent} unexpected child or role order")
    if version >= 3:
        check_v3_spans(node, children, context, data)


def diagnostic(item, data, version):
    code, action = item["code"], item["recovery"]
    start, end = span(item, data, utf8=code != "E0000")
    keys = {"event", "code", "start", "end", "recovery"}
    if action == "stop":
        check(code in {"E0000", "E0001", "E0002", "E0003", "E0004", "E0006", "E0009", "E0010"},
              "invalid fatal diagnostic")
    elif code == "E1503":
        check(version >= 2, "v2 syntax in a v1 event stream")
        keys.add("skipped")
        skip = item.get("skipped")
        check(action == "synchronize" and data[start:end] == b"borrow" and
              isinstance(skip, dict) and skip.keys() == {"start", "end"} and
              span(skip, data) == (start, end), "E1503 must skip only the borrow modifier")
    else:
        keys.update(("expected", "found"))
        expected = item["expected"]
        check(code == "E0005" and isinstance(expected, list) and expected and
              all(isinstance(x, str) and x for x in expected), "invalid expected tokens")
        check(item["found"] == ("EOF" if start == len(data) else data[start:end].decode())
              and (end > start or start == len(data)), "found token differs from original bytes")
        if action == "insert_missing_token":
            keys.add("inserted")
            insert = item["inserted"]
            a, b = span(insert, data)
            check(insert.keys() == {"text", "start", "end"} and a == b <= start and
                  [insert["text"]] == expected, "invalid virtual token")
        elif action == "synchronize":
            keys.add("skipped")
            skip = item["skipped"]
            a, b = span(skip, data)
            # A rejected production can start before its offending token.
            # The delimiter at start can also belong to the enclosing list.
            check(skip.keys() == {"start", "end"} and a <= start and (b == start or b >= end),
                  "invalid synchronization range")
        else:
            check(action == "error_node", "unknown recovery")
        if "related" in item:
            keys.add("related")
            check(isinstance(item["related"], list), "bad related locations")
            for location in item["related"]:
                span(location, data)
    if action != "stop":
        # Messages and session IDs are intentionally outside equivalence.
        item.pop("message", None)
        item.pop("id", None)
    check(item.keys() == keys, "wrong diagnostic fields")


@dataclass
class Result:
    exit: int | None = None
    events: list = field(default_factory=list)
    paths: list = field(default_factory=list)
    failure: str = ""
    index: int = 0
    expected: dict | None = None
    stderr: bytes = b""
    stdout_bytes: int = 0
    line_prefix: bytes = b""


def matches(item, expected):
    return all(item.get(k) == v for k, v in expected.items())


def validate(case, output, result, version=3):
    """Validate preorder with an explicit stack, even on malformed deep output."""
    data = case.data
    stack = []
    nodes = errors = 0
    summary = None
    pending = Counter()
    unmatched = None
    previous = None
    stopped = False
    events = result.events
    for index, line in enumerate(output.removesuffix(b"\n").split(b"\n")):
        result.index = index
        result.line_prefix = line[:512]
        check(index < MAX_EVENTS and b"\r" not in line, "event limit or CR in JSONL")
        check(summary is None, "output after Summary")
        item = json.loads(line.decode(), object_pairs_hook=unique, parse_constant=invalid_number,
                          parse_float=invalid_number)
        check(isinstance(item, dict), "event must be an object")
        events.append(item)
        result.line_prefix = b""
        event = item["event"]
        if event == "Node":
            check(not errors, "node after diagnostic")
            properties(item, data, version)
            kind = item["kind"]
            if not stack:
                check(not nodes and kind == "File" and item["role"] == "root"
                      and span(item, data) == (0, len(data)), "invalid or duplicate file root")
                path = "File"
            else:
                parent, siblings, parent_path = stack[-1]
                start = events[siblings[-1]]["end"] if siblings else parent["start"]
                check(start <= item["start"] and item["end"] <= parent["end"],
                      "child outside parent or siblings out of order")
                # E1503 leaves a normal parameter, so match the diagnostic to
                # the modifier between siblings instead of an ErrorType.
                if version >= 2 and item["role"] == "type_param":
                    gap = data[start:item["start"]]
                    gap = re.sub(rb"//[^\r\n]*", lambda m: b" " * len(m[0]), gap)
                    modifier = re.fullmatch(rb"\s*[<,]\s*(borrow)\s*", gap)
                    if modifier:
                        if parent["kind"] == "Function":
                            check(parent["role"] == "member" and (version == 2 or stack[-2][0]["kind"] == "Interface"),
                                  "missing borrowed parameter mode")
                        pending[start + modifier.start(1), start + modifier.end(1), "E1503"] += 1
                path = f"{parent_path}/{item['role']}[{len(siblings)}]:{kind}"
                siblings.append(index)
            result.paths.append(path)
            if kind.startswith("Error"):
                pending[item["start"], item["end"], item["code"]] += 1
            nodes += 1
            check(len(stack) < 256, "impossible protocol depth")
            stack.append((item, [], path))
            while stack and len(stack[-1][1]) == stack[-1][0]["children"]:
                parent, children, _ = stack.pop()
                shape(parent, children, stack[-1][0]["kind"] if stack else None, result, data, version)
        elif event == "Diagnostic":
            result.paths.append(f"Diagnostic[{errors}]")
            check(not stack and not stopped and errors < 100, "unfinished tree or extra diagnostic")
            diagnostic(item, data, version)
            key = (item["start"], item["code"], item["end"])
            check(previous is None or previous <= key, "diagnostic order")
            check(not errors or events[-2] != item, "duplicate diagnostic")
            previous = key
            stopped = item["recovery"] == "stop"
            if item["recovery"] in ("error_node", "synchronize"):
                gap = item.get("skipped", {"start": item["start"], "end": item["start"]})
                position = (gap["start"], gap["end"], item["code"])
                pending[position] -= 1
                if pending[position] < 0 and unmatched is None:
                    unmatched = index
            errors += 1
        else:
            result.paths.append("Summary")
            check(event == "Summary" and not stack, "unknown event or unfinished subtree")
            summary = item

    check(output.endswith(b"\n"), "missing final LF")
    check(summary is not None and not +pending, "missing Summary or unmatched error node or modifier")
    if unmatched is not None and not stopped and not case.truncated:
        result.index = unmatched
        raise ValueError("diagnostic without matching error node or modifier")
    invalid = bool(errors and events[nodes]["code"] == "E0000")
    check((not nodes) == invalid and (not invalid or errors == 1), "unexpected tree or E0000")
    expected = dict(event="Summary", version=version, status="error" if errors else "ok", bytes=len(data),
                    nodes=nodes, errors=errors, truncated=case.truncated)
    result.expected = expected
    check(summary == expected and type(summary["truncated"]) is bool and
          all(type(summary[k]) is int for k in ("version", "bytes", "nodes", "errors")),
          "wrong Summary fields or totals")
    check(bool(errors) == bool(case.exit) and (not case.truncated or errors == 100),
          "wrong error status or diagnostic cap")
    result.expected = None
    if case.nodes is not None:
        for i, (actual, want) in enumerate(itertools.zip_longest(events[:nodes], case.nodes)):
            if actual != want:
                result.index, result.expected = i, want
                raise ValueError("handwritten node mismatch")
    if case.diagnostics is not None:
        pairs = itertools.zip_longest(events[nodes:-1], case.diagnostics)
        for i, (actual, want) in enumerate(pairs):
            if (actual is None or want is None or not matches(actual, want)
                    or (case.nodes is not None and actual != dict(event="Diagnostic", **want))):
                result.index, result.expected = nodes + i, want
                raise ValueError("handwritten diagnostic mismatch")
    for want in case.required:
        if not any(matches(item, want) for item in events[:nodes]):
            result.expected = want
            raise ValueError("missing required node")


def feed(stream, data):
    try:
        with stream:
            stream.write(data)
    except OSError as exc:
        # Like subprocess.communicate, tolerate early pipe closure on Windows.
        if not isinstance(exc, BrokenPipeError) and not (os.name == "nt" and exc.errno == errno.EINVAL):
            raise


def drain(process, stream, limit, *, stdout=False, cut_after=0):
    output = bytearray()
    lines = 0
    with stream:
        while True:
            amount = min(65536, cut_after - len(output)) if cut_after else 65536
            chunk = stream.read1(amount)
            if not chunk:
                return bytes(output)
            output.extend(chunk)
            lines += chunk.count(b"\n")
            if len(output) > limit or (stdout and lines > MAX_EVENTS):
                process.kill()
                raise ValueError("stdout limit" if stdout else "stderr limit")


def execute(command, case, timeout):
    # On Windows even feeding stdin can block. Run all three pipes in parallel
    # so the deadline also applies to a child that never reads the input.
    with ExitStack() as handles:
        def destination(channel):
            if channel not in case.closed:
                return subprocess.PIPE
            reader, writer = os.pipe()
            os.close(reader)
            handles.callback(os.close, writer)
            return writer

        child = subprocess.Popen(command, stdin=subprocess.PIPE, stdout=destination("stdout"),
                                 stderr=destination("stderr"))
    with child, ThreadPoolExecutor(max_workers=3) as workers:
        limit = min(MAX_OUTPUT, max(256 * 1024, 256 * len(case.data)))
        out = workers.submit(drain, child, child.stdout, limit, stdout=True,
                             cut_after=case.cut_after) if child.stdout else None
        err = workers.submit(drain, child, child.stderr, MAX_STDERR) if child.stderr else None
        sent = workers.submit(feed, child.stdin, case.data)
        try:
            child.wait(timeout)
        except subprocess.TimeoutExpired:
            child.kill()
            child.wait()
            raise
        stdout = out.result() if out else b""
        stderr = err.result() if err else b""
        sent.result()
        return child.returncode, stdout, stderr


def run(command, case, version=3):
    result = Result()
    try:
        timeout = 60 if len(case.data) >= MIB else 10
        result.exit, output, result.stderr = execute(command, case, timeout)
        result.stdout_bytes = len(output)
        if case.exit != 2:
            validate(case, output, result, version)
            check(not result.stderr, "unexpected stderr")
        else:
            if case.cut_after:
                check(len(output) == case.cut_after, "stdout closed before requested prefix")
                first = output.split(b"\n", 1)[0]
                check(json.loads(first.decode(), object_pairs_hook=unique) == dict(
                    event="Node", kind="File", role="root", start=0, end=len(case.data), children=2048),
                    "missing initial File before broken pipe")
            else:
                check(not output, "stdout must be empty on input failure")
            if "stderr" not in case.closed:
                check(result.stderr.strip(), "missing tool failure message")
        check(result.exit == case.exit, f"expected exit {case.exit}, got {result.exit}")
    except (ValueError, OSError, KeyError, TypeError, RecursionError, subprocess.TimeoutExpired) as exc:
        result.failure = f"{type(exc).__name__}: {exc}"[:400]
    return result


def pack(data):
    # Preserve every input without embedding 64 MiB of identical padding.
    if len(data) >= CORPUS["LIMIT"] and data.count(b" ", 1) == len(data) - 1:
        return dict(prefix_hex=data[:1].hex(), spaces=len(data) - 1)
    return dict(zlib_base64=base64.b64encode(zlib.compress(data)).decode("ascii"))


def brief(item):
    text = json.dumps(item, ensure_ascii=True)
    return item if len(text) <= 1024 else text[:1024] + "..."


def compare(case, commands, version=3):
    record = dict(name=case.name, input=pack(case.data), bytes=len(case.data),
                  sha256=hashlib.sha256(case.data).hexdigest(), expected_exit=case.exit,
                  closed=list(case.closed), cut_after=case.cut_after)
    results = {key: run(command, case, version) for key, command in commands.items()}
    for key, r in results.items():
        info = record[key] = dict(exit=r.exit, stdout_bytes=r.stdout_bytes)
        if r.stderr:
            info["stderr"] = r.stderr[:512].decode(errors="replace")
        if r.failure:
            info["failure"] = r.failure
        elif r.events:
            info["summary"] = r.events[-1]

    reference, parser = results["reference"], results["parser"]
    pairs = itertools.zip_longest(reference.events, parser.events)
    diff = next((i for i, (left, right) in enumerate(pairs) if left != right), None)
    failures = [r.index for r in results.values() if r.failure]
    record["ok"] = not failures and diff is None
    if not record["ok"]:
        index = diff if diff is not None else min(failures)
        detail = record["first_difference"] = dict(event_index=index, streams_differ=diff is not None)
        for key, r in results.items():
            start = max(index - 2, 0)
            path = r.paths[index] if index < len(r.paths) else "<missing or invalid event>"
            context = detail[key] = dict(path=path, start_index=start,
                                         events=[brief(x) for x in r.events[start:index + 3]])
            if r.failure:
                context["failure_index"] = r.index
                context["expected"] = brief(r.expected)
                if r.line_prefix:
                    context["invalid_line_hex"] = r.line_prefix.hex()
    return record


def source_cases(version):
    frozen = ROOT / "tests/fixtures/v03/selfhost"
    for module in ("ast", "encode", "lexer", "parse", "parser", "scanner"):
        path = frozen / (module + ".lite")
        label = f"selfhost/{path.name}" if version == 1 else path.relative_to(ROOT).as_posix()
        yield Case(label, path.read_bytes(), required=(dict(kind="Function"),))
    folders = ["examples", "tests/v03", "tests/identity", "tests/cost"] if version == 3 else []
    standard = {f"std/{name}.lite" for name in ("ascii", "identity", "io", "option")}
    examples = {f"examples/{name}.lite" for name in ("add", "builder", "cycle", "player")}
    required = standard | examples
    functions = examples | {"std/ascii.lite", "std/io.lite"}
    if version >= 2:
        folders.extend(["selfhost/src", "std"])
        targets = ("lexer", "parser", "resolver")
        if version == 3:
            targets += ("checker", "native", "lite")
        drivers = {f"selfhost/src/cmd/{target}/main.lite" for target in targets}
        required.update(drivers)
        functions.update(drivers)
        required.update(f"selfhost/src/syntax/{name}.lite" for name in
                        ("scanner/scan", "ast/ast", "parse/parse", "encode/encode"))
    sources = []
    if version == 3:
        folders.extend(["tests/fixtures/v04/selfhost/src", "tests/fixtures/v04/std"])
        functions.update("tests/fixtures/v04/" + label for label in
                         ("std/ascii.lite", "std/io.lite", "selfhost/src/cmd/lexer/main.lite",
                          "selfhost/src/cmd/parser/main.lite", "selfhost/src/cmd/resolver/main.lite"))
    else:
        # New examples and test sources may use syntax unknown to either old parser.
        sources.extend((label, ROOT / label) for label in examples)
        for folder, names in (("v03", "ast generics lists loops main options resources sum"),
                              ("identity", "forged identity mixed reparse"),
                              ("cost", "base generic hand left lists right")):
            for stem in names.split():
                label = f"tests/{folder}/{stem}.lite"
                sources.append((label, ROOT / label))
    base = FROZEN if version == 2 else ROOT
    sources.extend((path.relative_to(base).as_posix(), path)
                   for folder in folders for path in (base / folder).rglob("*.lite") if path.is_file())
    sources.sort()
    if version == 1:
        sources.extend((name, FROZEN / name) for name in sorted(standard))
    for label, path in sources:
        data = path.read_bytes()
        needed = (dict(kind="Function"),) if label in functions else ()
        required.discard(label)
        yield Case(label, data, required=needed)
    check(not required, "missing acceptance inputs: " + ", ".join(sorted(required)))


def cases(version=3):
    for group in ("manual", "syntax", "recovery", "fatal", "generated"):
        yield from CORPUS[group]()
    if version >= 2:
        for case in V2["cases"](CORPUS):
            if version == 3 and case.name == "v2/borrow-on-method":
                case = V3["method_projection"](CORPUS, case)
            yield case
    if version == 3:
        yield from V3["cases"](CORPUS)
        yield Case("v3/batch", (FROZEN / "controls/sample.lite").read_bytes(), required=(
            dict(kind="Interface"), dict(kind="Name", role="type_param", text="S", mode="borrow"),
            dict(kind="Name", role="bound", text="Sink", children=1),
            dict(kind="Name", role="implements", text="Sink", children=1),
            dict(kind="FunctionType", mode="borrow"), dict(kind="Type", role="annotation", text="List"),
            dict(kind="Lambda"), dict(kind="Capture", mode="read"), dict(kind="LambdaParam", mode="read")))
    yield from source_cases(version)
    yield from CORPUS["streams"]()


def main():
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("--reference", required=True, type=Path)
    cli.add_argument("--parser", required=True, type=Path)
    cli.add_argument("--out", required=True, type=Path)
    cli.add_argument("--protocol", type=int, choices=(1, 2, 3), default=3,
                     help="expect v3 by default, or replay the frozen v1 or v2 suite")
    cli.add_argument("--case", action="append", help="select case by name, repeatable")
    args = cli.parse_args()
    commands = {"reference": [str(args.reference.resolve())], "parser": [str(args.parser.resolve())]}
    records = []
    report = dict(version=args.protocol, seed=CORPUS["SEED"], commands=commands, selected=args.case,
                  cases=records, complete=False)
    started = time.monotonic()
    try:
        check(args.reference.is_file() and args.parser.is_file(), "missing parser executable")
        check(not args.reference.samefile(args.parser), "reference and parser must be distinct")
        for case in cases(args.protocol):
            if args.case and case.name not in args.case:
                continue
            record = compare(case, commands, args.protocol)
            records.append(record)
            if not record["ok"]:
                report.setdefault("first_failure", case.name)
                print(f"FAIL {case.name} event {record['first_difference']['event_index']}", file=sys.stderr)
                if any(record[key]["exit"] is None for key in commands):
                    raise ValueError("parser could not complete within execution limits")
            check(time.monotonic() - started < 240, "suite time limit")
            if args.case and len(records) == len(set(args.case)):
                break
        if args.case:
            check(set(args.case) == {r["name"] for r in records}, "unknown --case")
        report["complete"] = True
    except (OSError, ValueError) as exc:
        report["error"] = str(exc)
        print(exc, file=sys.stderr)
    report["passed"] = sum(r["ok"] for r in records)
    report["total"] = len(records)
    report["ok"] = report["complete"] and report["passed"] == report["total"]
    report["seconds"] = round(time.monotonic() - started, 3)
    args.out.parent.mkdir(parents=True, exist_ok=True)
    args.out.write_text(json.dumps(report, separators=(",", ":")) + "\n", encoding="utf-8")
    print(f"parser conformance: {report['passed']}/{len(records)} passed, complete={report['complete']}")
    return 0 if report["ok"] else 1


if __name__ == "__main__":
    sys.exit(main())
