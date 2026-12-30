"""Independent structural, coordinate and cross-record checks for names v1."""
from collections import Counter
import json
from pathlib import Path
import re
import tomllib

ORDER = ("Module", "Import", "Scope", "Declaration", "Use", "Diagnostic", "Summary")
KINDS = ("alias function type enum interface field method variant type_parameter parameter local").split()
ROLES = "qualifier type read write move field call construct variant".split()
REASONS = dict(deferred="receiver_type", missing="not_found", inaccessible="private", error="dependency_error")
POSITION = {"file", "start", "end"}


def check(value, message):
    if not value:
        raise ValueError(message)


def unique(pairs):
    row = dict(pairs)
    check(len(row) == len(pairs), "duplicate JSON key")
    return row


def decode(data):
    check(data.endswith(b"\n") and b"\r" not in data, "expected LF terminated JSON Lines")
    rows = []
    for index, line in enumerate(data.split(b"\n")[:-1]):
        try:
            row = json.loads(line.decode("utf-8"), object_pairs_hook=unique)
            check(type(row) is dict and row["event"] in ORDER, "expected names v1 event")
            rows.append(row)
        except (ValueError, KeyError, RecursionError) as exc:
            raise ValueError(f"event[{index}] {exc}") from exc
    return rows


def mismatch(a, b, path=""):
    """Type-sensitive first field mismatch. Python's True == 1 would hide wire errors."""
    if type(a) is type(b):
        if isinstance(a, dict):
            for key in sorted(a.keys() | b.keys()):
                if key not in a or key not in b:
                    return path + "." + key
                diff = mismatch(a[key], b[key], path + "." + key)
                if diff:
                    return diff
            return None
        if isinstance(a, list):
            for i, (x, y) in enumerate(zip(a, b)):
                diff = mismatch(x, y, f"{path}[{i}]")
                if diff:
                    return diff
            return None if len(a) == len(b) else f"{path}[{min(len(a), len(b))}]"
        if a == b:
            return None
    return path or "."


def difference(expected, actual):
    for index in range(max(len(expected), len(actual))):
        left = expected[index] if index < len(expected) else None
        right = actual[index] if index < len(actual) else None
        field = mismatch(left, right)
        if field:
            return dict(event_index=index, field=field, expected=left, actual=right)


def span(row, files):
    file, start, end = row["file"], row["start"], row["end"]
    check(type(start) is int and type(end) is int and 0 <= start <= end <= len(files[file]),
          "invalid byte range")
    return file, start, end


def position(row, files):
    check(type(row) is dict and row.keys() == POSITION, "invalid position fields")
    return span(row, files)


def ordered(items):
    return (type(items) is list and items and all(type(x) is str and x for x in items)
            and sorted(set(items)) == items)


def validate(case, rows, std):
    project = "--project" in case.args
    files = {**case.files, **std}
    modules, owners, declarations, scopes = {}, {}, {}, set()
    enclosing = []
    uses, imports, cycles, aliases = set(), [], set(), set()
    counts = Counter()
    previous = ()
    for index, row in enumerate(rows):
        try:
            event = row["event"]
            if event == "Summary":
                check(index == len(rows) - 1, "early Summary")
                break
            order = (ORDER.index(event), row["module"], row.get("file"), row.get("start"),
                     row.get("end"), row.get("kind", row.get("role")), row.get("name"), row.get("code"))
            check(order >= previous, "out of order")
            previous = order
            counts[event] += 1
            module = row["module"]
            check(type(module) is str and module, "invalid module")
            fields = {"event", "module"}
            if project:
                fields.add("targets")
                check(ordered(row["targets"]), "missing, unsorted or repeated targets")
            if event == "Module":
                fields.add("files")
                check(module not in modules and ordered(row["files"]), "bad module members")
                modules[module] = row.get("targets")
                for name in row["files"]:
                    check(name in files and name not in owners, f"unknown or repeated member {name!r}")
                    expected = name if name in std else (
                        ".".join(name.split("/")[1:-1]) if project else name.removesuffix(".lite"))
                    check(expected == module, f"{name} belongs to {expected}")
                    owners[name] = module
            else:
                fields.update(POSITION)
                file, start, end = at = span(row, files)
                check(owners[file] == module and modules[module] == row.get("targets"),
                      "inconsistent source or target ownership")
                raw = files[file][start:end]
                if event in ("Declaration", "Use"):
                    check(re.fullmatch(rb"[a-zA-Z_][a-zA-Z_0-9]*", raw), "expected identifier bytes")
            if event == "Import":
                fields.update(("path", "alias", "state"))
                check(row["state"] in ("missing", "resolved", "error"), "bad import state")
                check(type(row["alias"]) is str and row["alias"], "bad import alias")
                check(type(row["path"]) is str and row["path"], "bad import path")
                if row["state"] != "error":
                    check(b"".join(raw.split()) == row["path"].encode(), "import range")
                    check((row["path"] in modules) == (row["state"] == "resolved"), "import availability")
                imports.append((at, module, row["path"], row["alias"]))
            elif event == "Scope":
                fields.update(("kind", "parent"))
                check(row["kind"] in ("function", "block", "arm"), "bad scope kind")
                while enclosing and (enclosing[-1][0] != file or enclosing[-1][2] <= start):
                    enclosing.pop()
                if row["kind"] == "function" and not enclosing:
                    check(row["parent"] is None, "function parent")
                else:
                    parent = position(row["parent"], files)
                    check(parent in scopes and parent[0] == file and parent[1] <= start and parent[2] >= end,
                          "invalid parent scope")
                    if row["kind"] == "function":
                        check(parent == enclosing[-1], "Lambda parent must be nearest scope")
                check(at not in scopes, "duplicate scope")
                scopes.add(at)
                enclosing.append(at)
            elif event == "Declaration":
                fields.update(("kind", "scope", "public", "name"))
                check(row["kind"] in KINDS and type(row["public"]) is bool, "bad declaration")
                check(raw.decode() == row["name"] and row["name"] != "_", "declaration spelling")
                scope = position(row["scope"], files)
                check(scope[0] == file, "declaration scope file")
                if row["kind"] in ("function", "type", "enum", "interface", "alias"):
                    check(scope == (file, 0, len(files[file])), "top-level scope")
                if row["kind"] == "local":
                    check(scope in scopes, "unknown local scope")
                if row["kind"] == "alias":
                    aliases.add((file, row["name"]))
                check(at not in declarations, "duplicate declaration event")
                declarations[at] = row
            elif event == "Use":
                fields.update(("role", "state"))
                check(at not in uses and row["role"] in ROLES, "duplicate use or invalid role")
                uses.add(at)
                state = row["state"]
                if state != "resolved":
                    fields.add("reason")
                    check(row["reason"] == REASONS[state], "wrong failure reason")
                if state == "deferred":
                    counts["deferred"] += 1
                    check(row["role"] in ("read", "write", "move", "field", "call"), "illegal deferral")
                if row["role"] == "field":
                    check(state == "deferred", "field needs receiver type")
                if state in ("resolved", "inaccessible"):
                    fields.add("definition")
                    target = row["definition"]
                    if "builtin" in target:
                        check(state == "resolved" and target == dict(builtin=raw.decode()), "builtin spelling")
                    else:
                        check(target.keys() == POSITION | {"kind"}, "definition fields")
                        decl = declarations[span(target, files)]
                        check(decl["name"] == raw.decode() and decl["kind"] == target["kind"],
                              "definition does not match declared name/kind")
                        if row["role"] == "qualifier":
                            check(decl["kind"] == "alias" and decl["file"] == file, "non-local qualifier")
                        if project:
                            check(set(row["targets"]) <= set(decl["targets"]), "unreachable definition")
            elif event == "Diagnostic":
                fields.update(("code", "related"))
                check(re.fullmatch(r"E[0-9]{4}", row["code"]) and type(row["related"]) is list,
                      "bad diagnostic")
                related = [position(p, files) for p in row["related"]]
                if row["code"] == "E0603":
                    cycles.update([at, *related])
                if "recovery" in row:
                    fields.add("recovery")
                    check(row["recovery"] in ("insert_missing_token", "error_node", "synchronize", "stop"),
                          "bad recovery action")
            check(row.keys() == fields, f"unexpected/missing fields {sorted(row.keys() ^ fields)}")
        except (TypeError, KeyError, ValueError, AttributeError) as exc:
            raise ValueError(f"event[{index}] {exc}: {str(row)[:400]}") from exc

    check(rows and rows[-1]["event"] == "Summary" and modules, "missing Summary or modules")
    summary = dict(event="Summary", phase="names", version=1, status="error" if case.exit else "ok",
                   modules=len(modules), files=len(owners), declarations=len(declarations), scopes=len(scopes),
                   uses=len(uses), deferred=counts["deferred"], errors=counts["Diagnostic"],
                   truncated=case.truncated)
    check(bool(counts["Diagnostic"]) == bool(case.exit), "exit disagrees with diagnostics")
    check(not mismatch(summary, rows[-1]), f"expected {summary}, got {rows[-1]}")
    if case.name == "cycle":
        check(cycles == {(f"src/{m}/f.lite", 7, 8) for m in "abc"}, "incomplete import cycle")
    for (file, _, _), module, path, alias in imports:
        check((file, alias) in aliases, f"missing alias {file} {alias}")
        if project and path in modules:
            check(set(modules[module]) <= set(modules[path]), f"missing inherited targets on {path}")
    if case.name.startswith(("selfhost-", "v04-selfhost-")):
        check_selfhost(case, rows, owners, declarations)
    for expected in case.required + case.forbidden:
        candidates = rows
        if case.name == "v04-selfhost-all" and expected.get("event") == "Summary":
            candidates = [v04_summary(rows, std)]
        found = any(all(k in row and row[k] == v for k, v in expected.items()) for row in candidates)
        check(found == (expected in case.required), f"{'unexpected' if found else 'missing'} {expected}")


def v04_summary(rows, std):
    """Keep the original summary assertion on the original bytes after validating the full stream."""
    frozen = Path(__file__).resolve().parents[1] / "fixtures/v04/std"
    counts = rows[-1].copy()
    limits = {}
    extra = set()
    for module in ("std.env", "std.fs"):
        original = (frozen / (module[4:] + ".lite")).read_bytes()
        check(std[module].startswith(original), f"changed historical prefix of {module}")
        limits[module] = len(original)
        if len(std[module]) > len(original):
            members = (("result.", "read", ("Present", "Value")) if module == "std.env"
                       else ("writer.", "call", ("WriteUtf8", "WriteBytes")))
            receiver, role, names = members
            for name in names:
                start = std[module].index((receiver + name).encode(), len(original)) + len(receiver)
                extra.add((module, start, start + len(name), role))
    fields = {"Scope": "scopes", "Declaration": "declarations", "Use": "uses"}
    for row in rows:
        limit = limits.get(row.get("file"))
        if limit is None or row["start"] < limit:
            continue
        check(row["event"] in fields, f"unexpected standard library extension: {row}")
        counts[fields[row["event"]]] -= 1
        if row.get("state") == "deferred":
            at = (row["file"], row["start"], row["end"], row["role"])
            check(at in extra and row["targets"] == ["resolver"], f"unexpected additional deferral: {row}")
            extra.remove(at)
            counts["deferred"] -= 1
    check(not extra, f"missing additional deferrals: {sorted(extra)}")
    return counts


def check_selfhost(case, rows, owners, declarations):
    """Check actual calls, not just totals or presence of a declaration."""
    entries = tomllib.loads(case.files["lite.toml"].decode("utf-8-sig"))["targets"]
    targets = sorted(entries) if "--all-targets" in case.args else [case.args[-1]]
    check({t for r in rows for t in r.get("targets", [])} == set(targets), "wrong selected targets")
    # Derive membership from the known entry points and the emitted import edges.
    # Inheriting all targets on every dependency can otherwise go unnoticed.
    edges = {module: set() for module in owners.values()}
    for row in rows:
        if row["event"] == "Import":
            edges[row["module"]].add(row["path"])
    reached = {module: [] for module in edges}
    for target in targets:
        pending = [entries[target]]
        while pending:
            module = pending.pop()
            if target not in reached[module]:
                reached[module].append(target)
                pending.extend(edges[module])
    for row in rows:
        if row["event"] == "Module":
            check(row["targets"] == reached[row["module"]], f"incorrect reachability {row['module']}")
    if "--all-targets" in case.args:
        missing = sorted(set(case.files) - {"lite.toml"} - owners.keys())
        check(not missing, f"uncovered selfhost files: {missing}")
    for file, module in owners.items():
        if not file.startswith("src/"):
            continue
        prefix = file.rsplit("/", 1)[0] + "/"
        for source in case.files:
            if source.startswith(prefix) and "/" not in source[len(prefix):]:
                check(owners.get(source) == module, f"omitted member {source}")
    calls = set()
    for row in rows:
        target = row.get("definition", {})
        if row.get("role") == "call" and "file" in target:
            decl = declarations[(target["file"], target["start"], target["end"])]
            calls.add((row["module"], decl["module"], decl["name"]))
    if "lexer" in targets:
        check(("cmd.lexer", "syntax.scanner", "Next") in calls, "missing lexer Next call")
    if set(targets) & {"parser", "resolver", "checker", "native", "lite"}:
        check(("syntax.parse", "syntax.scanner", "Next") in calls, "missing parser Next call")
    if "resolver" in targets:
        check(("cmd.resolver", "semantics.source", "Load") in calls, "missing resolver Load call")
    if set(targets) & {"resolver", "checker", "native", "lite"}:
        check(("semantics.source", "syntax.parse", "Parse") in calls, "missing source Parse call")
    if "checker" in targets:
        check(("cmd.checker", "semantics.source", "Load") in calls, "missing checker Load call")
        check(("cmd.checker", "semantics.check", "Run") in calls, "missing checker Run call")
        check("checker" in reached.get("semantics.resolve", []), "checker did not include name resolution")
    if "native" in targets:
        check(("cmd.native", "driver", "Run") in calls, "missing native driver call")
        check(("driver", "semantics.source", "Load") in calls, "missing native source load")
        api = "backend" if "lite" in entries else "semantics.check"
        check(("driver", api, "Generate") in calls, "missing in-process generation")
        check("native" in reached.get("semantics.resolve", []), "native did not include name resolution")
    if "lite" in entries:
        for name in ("resolver", "checker"):
            check(name not in reached.get("backend", []), f"{name} unexpectedly loads emission")
        if "lite" in targets:
            for module, function in (("driver", "BuildProject"), ("inspect", "Run"), ("query", "Run"),
                                     ("changes", "Run"), ("rebuild", "Run")):
                check(("cmd.lite", module, function) in calls, f"missing lite -> {module}.{function}")
            for function in ("RequireCheckedTarget", "Lower", "Emit"):
                check(("driver", "backend", function) in calls, f"missing driver -> backend.{function}")
            check(("query", "semantics.check", "Analyze") in calls, "query missing direct analysis")
