"""Type events v1. This consumer has no dependency on either producer."""

import json
import re
from collections import Counter, defaultdict
from dataclasses import dataclass
from functools import lru_cache


class Invalid(ValueError):
    pass


def require(ok, message):
    if not ok:
        raise Invalid(message)


def unique_object(items):
    row = dict(items)
    require(len(items) == len(row), "duplicate JSON property")
    return row


def reject_number(value):
    raise Invalid(f"not an integer: {value}")


def decode(line):
    require(line.endswith(b"\n") and b"\r" not in line, "expected LF-terminated JSON")
    row = json.loads(line.decode("utf8"), object_pairs_hook=unique_object,
                     parse_float=reject_number, parse_constant=reject_number)
    require(type(row) is dict, "expected a JSON object")
    return row


def fields(row, keys):
    require(type(row) is dict, "expected object")
    if row.keys() != keys:
        missing, extra = keys - row.keys(), row.keys() - keys
        message = []
        if missing:
            message.append(f"missing {sorted(missing)}")
        if extra:
            message.append(f"extra {sorted(extra)}")
        label = row.get("event", "object")
        if len(missing | extra) == 1:
            label = f"{label}.{next(iter(missing | extra))}"
        raise Invalid(f"{label}: {', '.join(message)}")


def natural(n):
    require(type(n) is int and n >= 0, f"expected non-negative integer, got {n!r}")


def flag(value):
    require(type(value) is bool, f"expected boolean, got {value!r}")


def string(s, empty=False):
    require(type(s) is str and (empty or s) and s.strip() == s and s.isprintable(),
            f"invalid string {s!r}")


def choice(value, values):
    require(type(value) is str and value in values, f"unexpected {value!r}, expected {values}")


def array(seq):
    require(type(seq) is list, "expected array")
    return seq


def strings(seq, ordered_set=False):
    for item in array(seq):
        string(item)
    if ordered_set:
        require(seq == sorted(set(seq)), "expected sorted set")


@lru_cache(maxsize=4096)
def type_name(s, empty=False):
    string(s, empty)
    if not s:
        return
    offset = 0

    def take(part):
        nonlocal offset
        if not s.startswith(part, offset):
            return False
        offset += len(part)
        return True

    def parse():
        nonlocal offset
        if take("fn(") or take("borrow fn(") or take("borrow mut fn("):
            if not take(")"):
                while True:
                    if not take("move "):
                        take("mut ")
                    parse()
                    if not take(", "):
                        break
                require(take(")"), f"invalid parameters {s!r}")
            require(take(" -> "), f"invalid function type {s!r}")
            parse()
            if take(" throws "):
                parse()
            return
        m = TYPE_PATH.match(s, offset)
        require(m and not m[0].startswith("std."), f"invalid type {s!r}")
        offset = m.end()
        if take("<"):
            parse()
            while take(", "):
                parse()
            require(take(">"), f"invalid arguments {s!r}")
            if m[0] == "Shared":
                take("?")

    parse()
    require(offset == len(s), f"noncanonical type {s!r}")


def type_args(values):
    for s in array(values):
        type_name(s)


TYPE_PATH = re.compile(r"[^\W\d]\w*(?:\.[^\W\d]\w*)*")
TRIVIA = re.compile(rb"(?:\s+|//[^\r\n]*)*")
PRIMITIVE_PAYLOAD = re.compile(rb"\s*(int|byte|bool|char|string)\s*\)")
LOCATION = {"file", "start", "end"}
BASE = LOCATION | {"event", "targets"}
REF = LOCATION | {"module", "kind"}
KINDS = "alias function type enum interface field method variant type_parameter parameter local".split()
CALLABLE = {"function", "method", "lambda"}
STATUS = {"known", "error", "unchecked", "blocked"}
MODES = {"read", "mut", "move"}
ROLES = "value receiver argument return initializer condition assignment".split()
INSTANCE = "declaration receiver_type owner_arguments type_arguments"
SCHEMA = {
    "Declaration": "kind name type mode public",
    "Body": "declaration status",
    "Expression": "type expected role status",
    "Conversion": "role from to kind",
    "Binding": "role status declaration contracts reason",
    "Call": INSTANCE + " contracts receiver_mode modes result_type throws valid",
    "Capture": "declaration mode lambda",
    "Access": "mode path declaration related ordinal",
    "Cleanup": "exit path owner action origin ordinal",
    "Instance": INSTANCE,
    "CallEdge": "caller declaration kind caller_arguments arguments",
    "Effects": INSTANCE + " io effects requires_gc status path",
    "Diagnostic": "code reason related",
}
RANK = {name: i for i, name in enumerate(SCHEMA)}
DETAIL = {name: BASE | set(keys.split()) for name, keys in SCHEMA.items()}
SUMMARY = set("event version phase targets status files counts errors blocked truncated stats".split())
STATS = {"types", "type_args", "hits", "blocks"}


def declaration_fields(kind):
    keys = DETAIL["Declaration"]
    if kind in ("function", "method", "type", "interface", "enum"):
        keys = keys | {"type_parameters", "constraints"}
    if kind in ("function", "method"):
        keys = keys | {"parameters", "throws"}
    if kind == "type":
        keys = keys | {"implements"}
    if kind == "variant":
        keys = keys | {"payload"}
    return keys


def loc(row):
    return row["file"], row["start"], row["end"]


def identity(d):
    return (*loc(d), d["kind"])


def substitution(row):
    return (row["receiver_type"], tuple(row["owner_arguments"]), tuple(row["type_arguments"]))


@dataclass
class Inputs:
    # Reachability and module names are supplied by the test inventory, never by events.
    sources: dict
    modules: dict
    targets: dict

    def span(self, row, targets, *, nested=True, point=False):
        if nested:
            fields(row, LOCATION)
        file, start, end = loc(row)
        string(file)
        natural(start)
        natural(end)
        for t in targets:
            require(file in self.targets[t], f"{file!r} outside {t}")
        text = self.sources[file]
        require(start <= end <= len(text) and (point or start < end), f"invalid span {loc(row)}")
        for i in (start, end):
            if i < len(text) and text[i] & 0xc0 == 0x80:
                # An invalid input byte may itself look like a continuation.
                for j in range(max(0, i - 3), i):
                    width = next((w for b, w in ((240, 4), (224, 3), (194, 2)) if text[j] >= b), 0)
                    if j + width > i:
                        try:
                            text[j:j + width].decode("utf8")
                        except UnicodeError:
                            continue
                        raise Invalid(f"split UTF-8 scalar at {file}:{i}")
        return text[start:end]


def check_declaration(row, name):
    kind = row["kind"]
    choice(kind, KINDS)
    flag(row["public"])
    string(row["name"])
    require(name == row["name"].encode(), "declaration does not name source bytes")
    choice(row["mode"], MODES | {"", "borrow", "write"})
    try:
        type_name(row["type"], kind != "variant")
    except (Invalid, TypeError) as exc:
        raise Invalid(f"Declaration.type: {exc}") from exc
    if kind == "variant":
        try:
            type_name(row["payload"], True)
        except (Invalid, TypeError) as exc:
            raise Invalid(f"Declaration.payload: {exc}") from exc
    if "type_parameters" in row:
        for p in array(row["type_parameters"]):
            fields(p, {"name", "borrow"})
            string(p["name"])
            flag(p["borrow"])
        for c in array(row["constraints"]):
            string(c)
            owner, sep, constraint = c.partition(":")
            require(sep and owner.isidentifier(), f"invalid constraint {c!r}")
            type_name(constraint)
    if "implements" in row:
        type_args(row["implements"])
    if "parameters" in row:
        for p in array(row["parameters"]):
            fields(p, {"type", "mode"})
            type_name(p["type"], True)
            choice(p["mode"], MODES)
        type_name(row["throws"], True)


def check_variants(inputs, declarations):
    """Match by lexical containment within each target, independent of emission order."""
    owners = defaultdict(list)
    variants = []
    for (target, _), r in declarations.items():
        if r["kind"] == "enum":
            owners[target, r["file"]].append(r)
        elif r["kind"] == "variant":
            variants.append((target, r))
    for target, r in variants:
        file, start, end = loc(r)
        src = inputs.sources[file]
        owner = max((d for d in owners[target, file] if d["end"] < start),
                    key=lambda d: d["end"], default=None)
        require(owner, f"Declaration.type: no enclosing enum for {target} {loc(r)}")
        header = re.sub(rb"//[^\r\n]*", b"", src[owner["end"]:start])
        require(b"{" in header and b"}" not in header, f"Declaration.type: outside enum at {loc(r)}")
        require(r["type"] == owner["type"] and r["type"].split("<", 1)[0].split(".")[-1] == owner["name"],
                f"Declaration.type: expected owner {owner['type']!r} for {target} {loc(r)}")
        # A payload is parenthesized. Ignore whitespace and line comments between tokens.
        next_token = TRIVIA.match(src, end).end()
        has_payload = src[next_token:next_token + 1] == b"("
        require(bool(r["payload"]) == has_payload, f"Declaration.payload: wrong presence at {loc(r)}")
        if has_payload:
            # Primitive payloads have no aliases or context-dependent qualification.
            primitive = PRIMITIVE_PAYLOAD.match(src, next_token + 1)
            if primitive:
                require(r["payload"] == primitive[1].decode(), f"Declaration.payload: wrong type at {loc(r)}")


def check_summary(row, inputs, exit_code):
    fields(row, SUMMARY)
    natural(row["version"])
    require(row["event"] == "Summary" and row["version"] == 1 and row["phase"] == "check",
            "wrong phase or version")
    require(row["targets"] == sorted(inputs.targets), "wrong summary targets")
    choice(row["status"], {"ok", "error"})
    flag(row["truncated"])
    fields(row["stats"], STATS)
    fields(row["counts"], set(SCHEMA))
    for n in [row["files"], row["errors"], row["blocked"], *row["stats"].values(),
              *row["counts"].values()]:
        natural(n)
    require(row["files"] == len(set().union(*inputs.targets.values())), "wrong file count")
    require(row["errors"] == row["counts"]["Diagnostic"], "wrong errors")
    require(row["blocked"] <= row["counts"]["Binding"], "impossible blocked count")
    require(exit_code in (0, 1) and (exit_code == 0) == (row["status"] == "ok"),
            "exit/status mismatch")
    if row["errors"] or row["blocked"] or row["truncated"]:
        require(exit_code == 1, "false success")


class Stream:
    def __init__(self, inputs, no_gc):
        self.inputs = inputs
        self.no_gc = no_gc
        self.rows = []
        self.counts = Counter({k: 0 for k in SCHEMA})
        self.blocked = 0
        self.problem = False
        self.previous = -1
        self.diagnostic = None
        self.seen = set()
        self.ordinal = Counter()
        self.declarations = {}
        self.bodies = {}
        self.expressions = {}
        self.invalid_calls = set()
        self.instances = set()
        self.concrete = set()
        self.effects = set()
        self.main = set()
        self.reserved = set()
        self.backedges = set()
        self.move_conflicts = set()
        self.unknown_calls = set()
        self.gc_errors = set()
        self.references = []

    def ref(self, d, *, nullable=False, builtin=False, kinds=None):
        if nullable and d is None:
            return
        if builtin and type(d) is dict and "builtin" in d:
            fields(d, {"builtin"})
            string(d["builtin"])
            return
        fields(d, REF)
        choice(d["kind"], kinds or KINDS + ["lambda"])
        self.inputs.span(d, self.targets, nested=False)
        require(d["module"] == self.inputs.modules[d["file"]], f"bad module {d!r}")
        for target in self.targets:
            key = (target, identity(d))
            if d["kind"] == "lambda":
                self.references.append((target, loc(d)))
            else:
                require(key in self.declarations, f"undeclared reference {key}")

    def position(self, p):
        self.inputs.span(p, self.targets, point=True)

    def detail(self, r):
        e = r.get("event")
        choice(e, RANK)
        require(RANK[e] >= self.previous, f"out-of-order family {e}")
        if self.previous == RANK["Declaration"] and e != "Declaration":
            check_variants(self.inputs, self.declarations)
        self.previous = RANK[e]
        keys = DETAIL[e]
        if e == "Declaration":
            keys = declaration_fields(r.get("kind"))
        if e == "Access" and "backedge" in r:
            require(r["backedge"] is True, "Access.backedge must be true when present")
            keys = keys | {"backedge"}
        fields(r, keys)
        self.targets = r["targets"]
        strings(self.targets, True)
        require(self.targets and set(self.targets) <= self.inputs.targets.keys(), "bad targets")
        at = loc(r)
        source = self.inputs.span(r, self.targets, nested=False, point=e in ("Diagnostic", "Cleanup"))
        self.counts[e] += 1
        self.problem |= r.get("status", "known") != "known" or r.get("valid") is False
        d = r.get("declaration")
        if e == "Declaration":
            check_declaration(r, source)
        if e in {"Body", "Expression"}:
            choice(r["status"], STATUS)
        if e == "Body":
            self.ref(d, kinds=CALLABLE)
            require(d["file"] == at[0] and at[1] <= d["start"] < d["end"] <= at[2],
                    "body outside declaration")
            if d["kind"] == "lambda":
                require(loc(d) == at, "lambda range mismatch")
        if e in {"Expression", "Conversion"}:
            choice(r["role"], ROLES)
        if e == "Expression":
            type_name(r["type"], r["status"] != "known")
            type_name(r["expected"], True)
        if e == "Conversion":
            choice(r["kind"], {"numeric_widening", "nullable_shared", "contextual", "borrow"})
            type_name(r["from"], r["kind"] == "contextual")
            type_name(r["to"])
            require(r["from"] != r["to"], "identity conversion")
            if r["kind"] == "numeric_widening":
                require((r["from"], r["to"]) == ("byte", "int"), "invalid widening")
        if e in {"Binding", "Call"}:
            self.ref(d, nullable=True, builtin=True)
            for contract in array(r["contracts"]):
                self.ref(contract, kinds={"method"})
            positions = list(map(loc, r["contracts"]))
            require(positions == sorted(set(positions)), "unsorted or duplicate contracts")
        if e == "Binding":
            require(source.decode("utf8").isidentifier(), "binding must name one identifier")
            choice(r["role"], {"read", "write", "move", "call", "field"})
            choice(r["status"], {"known", "blocked"})
            if r["status"] == "known":
                require(r["reason"] == "", "known binding with reason")
                require((d is None) == (len(positions) > 1), "missing or ambiguous binding")
            else:
                string(r["reason"])
                self.blocked += 1
        if e in {"Call", "Instance", "Effects"}:
            type_name(r["receiver_type"], True)
            type_args(r["owner_arguments"])
            type_args(r["type_arguments"])
        if e == "Call":
            flag(r["valid"])
            choice(r["receiver_mode"], {"mut", "read"})
            require(r["receiver_type"] or r["receiver_mode"] == "read", "missing receiver")
            for mode in array(r["modes"]):
                choice(mode, MODES)
            type_name(r["result_type"], not r["valid"])
            type_name(r["throws"], True)
        if e == "Capture":
            require(source.decode("utf8").isidentifier(), "capture must name one identifier")
            self.ref(d, kinds={"local", "parameter"})
            choice(r["mode"], {"read", "mut"})
            self.position(r["lambda"])
            f, a, b = loc(r["lambda"])
            require(f == at[0] and a <= at[1] < at[2] <= b, "capture outside lambda")
            self.references.extend((t, loc(r["lambda"])) for t in self.targets)
        if e in {"Access", "Cleanup"}:
            require(r["path"], f"{e}.path: empty path")
            string(r["path"])
            natural(r["ordinal"])
        if e == "Access":
            self.ref(d, nullable=True)
            choice(r["mode"], "read write move reserve activate cancel borrow borrow_mut release reinitialize".split())
            if r["related"] is not None:
                self.position(r["related"])
        if e == "Cleanup":
            require(r["exit"] in ("return", "throw", "propagate", "break", "continue", "scope", "yield"),
                    f"Cleanup.exit: unexpected {r['exit']!r}")
            choice(r["action"], {"drop", "transfer", "release"})
            choice(r["owner"], {"caller", "callee"})
            self.position(r["origin"])
        if e in {"Instance", "Effects"}:
            self.ref(d, kinds=CALLABLE)
            require(loc(d) == at, "instance/declaration position mismatch")
        if e == "CallEdge":
            self.ref(r["caller"], kinds=CALLABLE)
            self.ref(d, nullable=True, kinds=CALLABLE)
            choice(r["kind"], {"direct", "dispatch", "indirect", "address"})
            require(d is not None or r["kind"] == "indirect", "missing edge target")
            type_args(r["caller_arguments"])
            type_args(r["arguments"])
            self.problem |= d is None
        if e == "Effects":
            strings(r["io"], True)
            strings(r["effects"], True)
            flag(r["requires_gc"])
            choice(r["status"], {"known", "blocked"})
            for p in array(r["path"]):
                self.position(p)
            self.problem |= self.no_gc and r["requires_gc"]
        if e == "Diagnostic":
            string(r["reason"])
            string(r["code"])
            require(re.fullmatch("E[0-9]{4}", r["code"]), "invalid diagnostic code")
            key = (at[0], at[1], r["code"], at[2])
            require(self.diagnostic is None or key >= self.diagnostic, "diagnostic order")
            self.diagnostic = key
            for p in array(r["related"]):
                self.position(p)
        for t in self.targets:
            self.register(t, at, e, r)
        self.rows.append(r)

    def register(self, t, at, e, r):
        site = t, at
        extra = r.get("role")
        if e == "Declaration":
            self.declarations[t, identity(r)] = r
        elif e == "Body":
            k = t, identity(r["declaration"])
            require(k not in self.bodies, f"duplicate body for {k}")
            self.bodies[k] = at
        elif e == "Expression":
            self.expressions[site, extra] = r
        elif e == "Conversion":
            expr = self.expressions.get((site, extra))
            require(expr and expr["status"] == "known", "conversion without known expression")
            require(r["kind"] == "contextual" or expr["type"] == r["from"], "wrong conversion source")
            require(expr["expected"] == r["to"], "wrong conversion target")
        elif e in {"Access", "Cleanup"}:
            extra = r["ordinal"]
            require(extra == self.ordinal[site, e], f"ordinal gap or reorder at {site}")
            self.ordinal[site, e] += 1
            if e == "Access":
                if "backedge" in r:
                    require(r["mode"] == "move", "Access.backedge must mark a move")
                    self.backedges.add(site)
                key = (site, r["path"])
                if r["mode"] == "reserve":
                    self.reserved.add(key)
                elif r["mode"] in ("activate", "cancel"):
                    require(key in self.reserved, f"{r['mode']} before reserve at {site}")
        elif e == "Call" and not r["valid"]:
            self.invalid_calls.add(site)
        elif e == "CallEdge":
            d = r["declaration"]
            if d is None:
                self.unknown_calls.add(site)
            extra = (identity(r["caller"]), tuple(r["caller_arguments"]), r["kind"],
                     identity(d) if d else None, tuple(r["arguments"]))
            require(site not in self.invalid_calls, "edge from invalid call")
            for ref, args in [(r["caller"], r["caller_arguments"]), (d, r["arguments"])]:
                if ref is not None:
                    require((t, identity(ref), tuple(args)) in self.concrete,
                            f"edge references absent instance {ref} {args}")
        elif e in {"Instance", "Effects"}:
            extra = substitution(r)
            key = (site, extra)
            if e == "Instance":
                self.instances.add(key)
                self.concrete.add((t, identity(r["declaration"]), extra[1] + extra[2]))
                decl = self.declarations.get((t, identity(r["declaration"])))
                if decl and decl["kind"] == "function" and decl["name"] == "Main":
                    self.main.add(t)
            else:
                require(key in self.instances, "effects without instance")
                self.effects.add(key)
        elif e == "Diagnostic":
            extra = r["code"]
            if extra == "E0205":
                related = {(t, loc(p)) for p in r["related"]}
                self.move_conflicts.update(related | {site})
                if site in related:
                    require(site in self.backedges, f"Access.backedge: missing for repeated move at {site}")
            if extra == "E0501":
                self.gc_errors.add(site)
        key = (site, e, extra)
        require(key not in self.seen, f"duplicate {key}")
        self.seen.add(key)

    def finish(self, summary, exit_code, library):
        require(self.counts == summary["counts"], "detail/summary counts mismatch")
        require(self.blocked == summary["blocked"], "wrong blocked count")
        require(not self.problem or exit_code == 1, "false success with failed facts")
        require(not summary["truncated"], "truncated stream cannot establish conformance")
        require(self.effects == self.instances, "missing effects")
        if self.previous == RANK["Declaration"]:
            check_variants(self.inputs, self.declarations)
        require(self.backedges <= self.move_conflicts, "Access.backedge without matching move conflict")
        if library and self.no_gc:
            for target, (file, a, b) in self.unknown_calls:
                require(any(t == target and f == file and a <= x <= y <= b
                            for t, (f, x, y) in self.gc_errors),
                        f"Diagnostic.code: missing E0501 for indirect library call at {file}:{a}")
        for t, at in self.references:
            require((t, (*at, "lambda")) in self.bodies, f"missing lambda body {t} {at}")
        if exit_code == 0:
            if library:
                for (t, ref), decl in self.declarations.items():
                    if (decl["kind"] == "function" and decl["public"] and not decl["type_parameters"]
                            and self.inputs.modules[decl["file"]] == t):
                        require((t, ref) in self.bodies, f"Body.declaration: missing library body {ref}")
                        require((t, ref, ()) in self.concrete, f"Instance.declaration: missing library root {ref}")
            else:
                require(self.main == self.inputs.targets.keys(), "missing Main instance")
                require({site[0] for site, _ in self.expressions} == self.inputs.targets.keys(),
                        "missing expression facts for a target")
                for t, ref in self.declarations:
                    decl = self.declarations[t, ref]
                    if decl["kind"] == "function" and decl["name"] == "Main":
                        require((t, ref) in self.bodies, f"missing Main body for {t}")
            require(self.declarations, "no declarations in checked program")
        else:
            require(summary["errors"] or self.problem, "unexplained error")


def validate(lines, inputs, exit_code, *, count_only=False, no_gc=True, library=False):
    require(exit_code in (0, 1), f"unexpected process status {exit_code}")
    state = Stream(inputs, no_gc)
    summary = None
    i = 0
    try:
        for i, line in enumerate(lines, 1):
            require(summary is None, "event after Summary")
            row = decode(line)
            if row.get("event") == "Summary":
                check_summary(row, inputs, exit_code)
                summary = row
            else:
                require(not count_only, "detail in count-only mode")
                try:
                    state.detail(row)
                except (Invalid, TypeError) as exc:
                    family = str(row.get("event", "unknown"))
                    if str(exc).startswith((family + ".", family + ":", "Declaration.")):
                        raise
                    raise Invalid(f"{family}: {exc}") from exc
        require(summary is not None, "missing Summary")
        if not count_only:
            state.finish(summary, exit_code, library)
    except (ValueError, TypeError, RecursionError, KeyError) as exc:
        raise Invalid(f"line {i}: {exc}") from exc
    return state.rows, summary
