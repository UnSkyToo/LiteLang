"""Names v1 inputs. Coordinates come from literals, never from a compiler."""
from dataclasses import dataclass
from pathlib import Path
import tomllib

ROOT = Path(__file__).resolve().parents[2]
PROJECT = ("--project", "lite.toml")
ALL = PROJECT + ("--all-targets",)
ONE = b'[project]\nname="demo"\nsource="src"\n[targets]\napp="cmd.app"\n'
ENTRY = "src/cmd/app/main.lite"
MAIN = "main.lite"
ORDER = ("Module", "Import", "Scope", "Declaration", "Use", "Diagnostic", "Summary")


@dataclass
class Case:
    name: str
    files: dict
    args: tuple = (MAIN,)
    exit: int = 0
    exact: list | None = None
    # Each partial row must occur, even if both implementations omit it.
    required: tuple = ()
    forbidden: tuple = ()
    truncated: bool = False
    closed_stdout: bool = False


def loc(file, start, end):
    return dict(file=file, start=start, end=end)


def mark(files, file, token, occurrence=1):
    raw = token.encode()
    offset = -len(raw)
    for _ in range(occurrence):
        offset = files[file].index(raw, offset + len(raw))
    return loc(file, offset, offset + len(raw))


def definition(at, kind):
    return dict(**at, kind=kind)


def use(at, role, target=None, reason=None):
    row = dict(event="Use", **at, role=role)
    if target is not None:
        row["definition"] = dict(builtin=target) if isinstance(target, str) else target
    if reason is not None:
        row["reason"] = reason
    row["state"] = {None: "resolved", "not_found": "missing", "private": "inaccessible",
                    "dependency_error": "error", "receiver_type": "deferred"}[reason]
    return row


def diagnostic(at, code, *related, **extra):
    return dict(event="Diagnostic", **at, code=code, related=list(related), **extra)


class Manual:
    """Only expand repeated fields of hand-specified rows. No source analysis."""
    def __init__(self, files):
        self.files = files
        self.rows = []

    def module(self, module, files, *targets):
        self.common = dict(module=module)
        if targets:
            self.common["targets"] = list(targets)
        self.add(dict(event="Module", files=files))

    def add(self, row):
        self.rows.append({**self.common, **row})

    def scope(self, at, parent=None):
        self.add(dict(event="Scope", **at, kind="block" if parent else "function", parent=parent))

    def declare(self, at, kind, name, scope=None, public=False):
        if scope is None:
            scope = loc(at["file"], 0, len(self.files[at["file"]]))
        self.add(dict(event="Declaration", **at, kind=kind, name=name, scope=scope, public=public))
        return definition(at, kind)

    def finish(self, name, counts, args=(MAIN,)):
        files, modules, scopes, declarations, uses, deferred, errors = counts
        self.rows.sort(key=lambda r: (ORDER.index(r["event"]), r["module"],
                                      r.get("file", ""), r.get("start", 0)))
        self.rows.append(dict(event="Summary", version=1, phase="names", files=files,
                              modules=modules, scopes=scopes, declarations=declarations,
                              uses=uses, deferred=deferred, errors=errors, truncated=False,
                              status="error" if errors else "ok"))
        return Case(name, self.files, args, int(errors > 0), self.rows)


def local_cases():
    for last in ("x", "y"):
        m = Manual({MAIN: f"int Main() {{ let x = 42; return {last}; }}".encode()})
        m.module("main", [MAIN])
        body = loc(MAIN, 11, 36)
        m.scope(body)
        m.declare(loc(MAIN, 4, 8), "function", "Main")
        x = m.declare(loc(MAIN, 17, 18), "local", "x", body)
        m.add(use(loc(MAIN, 0, 3), "type", "int"))
        if last == "x":
            m.add(use(loc(MAIN, 32, 33), "read", x))
        else:
            m.add(use(loc(MAIN, 32, 33), "read", reason="not_found"))
            m.add(diagnostic(loc(MAIN, 32, 33), "E0103"))
        yield m.finish("local-" + last, (1, 1, 1, 2, 2, 0, int(last == "y")))

    files = {MAIN: (b"int Main() {\n    let x = 10;\n    if (true) {\n"
                    b"        let x = 32;\n        return x;\n    }\n    return 0;\n}")}
    m = Manual(files)
    m.module("main", [MAIN])
    outer = loc(MAIN, 11, len(files[MAIN]))
    inner = loc(MAIN, 43, 88)
    m.scope(outer)
    m.scope(inner, outer)
    m.declare(loc(MAIN, 4, 8), "function", "Main")
    first = loc(MAIN, 21, 22)
    x = m.declare(first, "local", "x", outer)
    m.declare(loc(MAIN, 57, 58), "local", "x", inner)
    m.add(use(loc(MAIN, 0, 3), "type", "int"))
    m.add(use(loc(MAIN, 80, 81), "read", x))
    m.add(diagnostic(loc(MAIN, 57, 58), "E1401", first))
    yield m.finish("shadow", (1, 1, 2, 3, 2, 0, 1))

    files = {MAIN: b"int Main() { let x = 1; let x = x; let x = x; return x; }"}
    m = Manual(files)
    m.module("main", [MAIN])
    body = loc(MAIN, 11, len(files[MAIN]))
    m.scope(body)
    m.declare(loc(MAIN, 4, 8), "function", "Main")
    first = loc(MAIN, 17, 18)
    x = m.declare(first, "local", "x", body)
    for number in (2, 4):
        repeated = mark(files, MAIN, "x", number)
        m.declare(repeated, "local", "x", body)
        m.add(diagnostic(repeated, "E0101", first))
    m.add(use(loc(MAIN, 0, 3), "type", "int"))
    for number in (3, 5, 6):
        m.add(use(mark(files, MAIN, "x", number), "read", x))
    yield m.finish("keep-first", (1, 1, 1, 4, 4, 0, 2))

    files = {MAIN: b"int Read(Box box) { return box.Get(box.Value); }\ntype Box {}"}
    m = Manual(files)
    m.module("main", [MAIN])
    body = mark(files, MAIN, "{ return box.Get(box.Value); }")
    m.scope(body)
    m.declare(mark(files, MAIN, "Read"), "function", "Read")
    box = m.declare(mark(files, MAIN, "box"), "parameter", "box", body)
    typ = m.declare(mark(files, MAIN, "Box", 2), "type", "Box")
    m.add(use(loc(MAIN, 0, 3), "type", "int"))
    m.add(use(mark(files, MAIN, "Box"), "type", typ))
    for number in (2, 3):
        m.add(use(mark(files, MAIN, "box", number), "read", box))
    m.add(use(mark(files, MAIN, "Get"), "call", reason="receiver_type"))
    m.add(use(mark(files, MAIN, "Value"), "read", reason="receiver_type"))
    yield m.finish("receiver", (1, 1, 1, 3, 6, 2, 0))


def homonyms():
    main = (b"import math;\nimport other;\nint Main() {\n    let x = math.Sum(10, 12);\n"
            b"    return math.Sum(x, other.Sum(8, 12));\n}\n")
    for private in ("", "math", "other"):
        files = {MAIN: main, "unrelated.lite": b"??", "lite.toml": b"invalid"}
        for module in ("math", "other"):
            files[module + ".lite"] = ((b"    " if private == module else b"pub ") +
                                       b"int Sum(int a, int b) { return a + b; }\n")
        m = Manual(files)
        m.module("main", [MAIN])
        body = loc(MAIN, main.index(b"{"), main.index(b"}") + 1)
        m.scope(body)
        m.declare(mark(files, MAIN, "Main"), "function", "Main")
        x = m.declare(mark(files, MAIN, "x"), "local", "x", body)
        m.add(use(mark(files, MAIN, "int"), "type", "int"))
        m.add(use(mark(files, MAIN, "x", 2), "read", x))
        for module, calls in (("math", (57, 86)), ("other", (99,))):
            at = mark(files, MAIN, module)
            m.add(dict(event="Import", **at, path=module, alias=module, state="resolved"))
            alias = m.declare(at, "alias", module)
            dest = loc(module + ".lite", 8, 11)
            for start in calls:
                m.add(use(loc(MAIN, start - len(module) - 1, start - 1), "qualifier", alias))
                call = loc(MAIN, start, start + 3)
                m.add(use(call, "call", definition(dest, "function"),
                          "private" if module == private else None))
                if module == private:
                    m.add(diagnostic(call, "E0604", dest))
        for module in ("math", "other"):
            file = module + ".lite"
            m.module(module, [file])
            body = mark(files, file, "{ return a + b; }")
            m.scope(body)
            m.declare(loc(file, 8, 11), "function", "Sum", public=module != private)
            for start in (4, 12, 19):
                m.add(use(loc(file, start, start + 3), "type", "int"))
            for name, start in (("a", 16), ("b", 23)):
                param = m.declare(loc(file, start, start + 1), "parameter", name, body)
                start = files[file].rindex(name.encode())
                m.add(use(loc(file, start, start + 1), "read", param))
        errors = {"": 0, "math": 2, "other": 1}[private]
        yield m.finish("sum-" + (private or "public"), (3, 3, 3, 10, 18, 0, errors))


def aliases():
    sibling = "src/cmd/app/另 一个.lite"
    files = {"lite.toml": ONE, ENTRY: b"import lib.a as pick;\nint Main() { return pick.F() + Next(); }",
             sibling: "\ufeff// 中文💡\r\nimport lib.b as pick;\r\nint Next() { return pick.F(); }\r\n".encode(),
             "src/lib/a/f.lite": b"pub int F() { return 20; }",
             "src/lib/b/f.lite": b"pub int F() { return 22; }",
             "src/cmd/app/child/ignored.lite": b"??", "src/lib/b/neighbour.txt": b"??"}
    m = Manual(files)
    m.module("cmd.app", [ENTRY, sibling], "app")
    for file, suffix, name in ((ENTRY, "a", "Main"), (sibling, "b", "Next")):
        path = "lib." + suffix
        m.add(dict(event="Import", **mark(files, file, path), path=path, alias="pick", state="resolved"))
        alias = m.declare(mark(files, file, "pick"), "alias", "pick")
        body = loc(file, files[file].index(b"{"), files[file].index(b"}") + 1)
        m.scope(body)
        m.declare(mark(files, file, name), "function", name)
        m.add(use(mark(files, file, "int"), "type", "int"))
        m.add(use(mark(files, file, "pick", 2), "qualifier", alias))
        m.add(use(mark(files, file, "F"), "call", definition(loc(f"src/lib/{suffix}/f.lite", 8, 9), "function")))
    m.add(use(mark(files, ENTRY, "Next"), "call", definition(mark(files, sibling, "Next"), "function")))
    for suffix in ("a", "b"):
        file = f"src/lib/{suffix}/f.lite"
        m.module("lib." + suffix, [file], "app")
        m.scope(loc(file, 12, len(files[file])))
        m.declare(loc(file, 8, 9), "function", "F", public=True)
        m.add(use(loc(file, 4, 7), "type", "int"))
    yield m.finish("file-alias", (4, 3, 4, 6, 9, 0, 0), PROJECT)
    removed = {**files, sibling: files[sibling].replace(b"import lib.b as pick;", b"")}
    yield Case("removed-alias", removed, ALL, 1,
               required=(diagnostic(mark(removed, sibling, "pick"), "E0103"),),
               forbidden=(dict(event="Module", module="lib.b"),))


def projects():
    files = {
        "lite.toml": (b'\xef\xbb\xbf[targets]\r\nz = "cmd.z"\r\napp="cmd.app"\r\n'
                      b'[project] # comment\r\nname\t= "demo"\r\nsource="src"\r\n'),
        ENTRY: b"import left; import right; int Main() { return left.A() + right.B(); }",
        "src/cmd/z/main.lite": b"import left; int Main() { return left.A(); }",
        "src/left/a.lite": b"import common; pub int A() { return common.Value(); }",
        "src/right/b.lite": b"import common; pub int B() { return common.Value(); }",
        "src/common/x.lite": b"pub int Value() { return Next(); }",
        "src/common/y.lite": b"int Next() { return Value(); }",
        "src/common/empty.lite": b"",
    }
    for args, name, common in ((ALL, "all", ["app", "z"]), (PROJECT + ("--target", "z"), "z", ["z"])):
        expected = [dict(event="Module", module="left", targets=common),
                    dict(event="Module", module="common", targets=common,
                         files=["src/common/empty.lite", "src/common/x.lite", "src/common/y.lite"]),
                    dict(event="Module", module="cmd.z", targets=["z"])]
        if name == "all":
            expected.append(dict(event="Module", module="right", targets=["app"]))
        for a, b, fn in (("x", "y", "Next"), ("y", "x", "Value")):
            expected.append(dict(**use(mark(files, f"src/common/{a}.lite", fn), "call",
                                       definition(mark(files, f"src/common/{b}.lite", fn), "function")),
                                 targets=common))
        yield Case("diamond-" + name, files, args, required=tuple(expected) + (
            dict(event="Summary", modules=5 if name == "all" else 3),))

    for label, args in (("ambiguous", PROJECT), ("unknown", PROJECT + ("--target", "no")),
                        ("both", ALL + ("--target", "z")), ("mixed", ALL + (MAIN,))):
        yield Case("target-" + label, files, args, 2)
    for label, bad in (("parent", ONE.replace(b"src", b"../src")), ("duplicate", ONE + b'app="cmd.app"'),
                       ("unknown", ONE.replace(b"[targets]", b'x="demo"\n[targets]')),
                       ("reserved", ONE.replace(b"cmd.app", b"std.io")), ("encoding", ONE + b"\xff")):
        yield Case("manifest-" + label, {"lite.toml": bad, ENTRY: b"int Main() { return 0; }"}, ALL, 2)
    yield Case("no-entry", {}, exit=2)
    yield Case("no-args", {}, (), 2)
    yield Case("closed-stdout", {MAIN: b"int Main() { return 42; }"}, exit=2, closed_stdout=True)

    def project(main, **deps):
        return {"lite.toml": ONE, ENTRY: main,
                **{f"src/{k}/f.lite": v for k, v in deps.items()}}

    files = project(b"import bad; int Main() { return bad.F(); }")
    failed = use(mark(files, ENTRY, "F"), "call", reason="dependency_error")
    yield Case("missing-import", files, ALL, 1, required=(
        dict(event="Import", path="bad", alias="bad", state="missing", **loc(ENTRY, 7, 10)),
        diagnostic(loc(ENTRY, 7, 10), "E0601"), failed,
        use(mark(files, ENTRY, "bad", 2), "qualifier", definition(loc(ENTRY, 7, 10), "alias"))),
        forbidden=(dict(event="Diagnostic", code="E0604"), dict(event="Module", module="bad")))
    yield Case("missing-member", {**files, "src/bad/f.lite": b"pub int G() { return 0; }"}, ALL, 1,
               required=(use(mark(files, ENTRY, "F"), "call", reason="not_found"),
                         diagnostic(mark(files, ENTRY, "F"), "E0604")))
    files = {**files, "src/bad/f.lite": b"//\xffpub int F() {}", "src/cmd/app/g.lite": b"int G() { return lost; }"}
    yield Case("bad-utf8", files, ALL, 1, required=(
        dict(event="Diagnostic", code="E0000", **loc("src/bad/f.lite", 2, 3)), failed,
        diagnostic(mark(files, "src/cmd/app/g.lite", "lost"), "E0103")),
        forbidden=(dict(event="Diagnostic", code="E0604"),))
    files = project(b"import a; int Main() { return 0; }", a=b"import b;", b=b"import c;", c=b"import a;")
    yield Case("cycle", files, ALL, 1, required=(dict(event="Diagnostic", code="E0603"),))
    # The entry sorts after its dependency, has no Main and is itself in
    # the cycle. The incoming edge must still point back to the entry.
    files = project(b"import a;", a=b"import cmd.app;")
    yield Case("cycle-entry-no-main", files, ALL, 1, required=(
        diagnostic(loc("src/a/f.lite", 7, 14), "E0603", loc(ENTRY, 7, 8)),))
    prefix = b"import a; pub int Visible(){return 1;}"
    files = project(b"import bad; int Main(){ return bad.Visible(); }",
                    bad=prefix + b"\xfftrailer", a=b"pub int Hidden(){return 2;}")
    yield Case("invalid-complete-prefix", files, ALL, 1,
               required=(diagnostic(loc("src/bad/f.lite", len(prefix), len(prefix)+1),
                                    "E0000", recovery="stop"),
                         use(mark(files, ENTRY, "Visible"), "call", reason="dependency_error")),
               forbidden=(dict(event="Module", module="a"),dict(event="Declaration",name="Visible"),
                          dict(event="Diagnostic", code="E0604")))
    files = project(b"import a as tree; import b as tree; int Main() { return tree.F(); }",
                    a=b"pub int F() { return 1; }", b=b"pub int F() { return 2; }")
    yield Case("alias-conflict", files, ALL, 1, required=(
        diagnostic(mark(files, ENTRY, "tree", 2), "E0602", mark(files, ENTRY, "tree")),
        use(mark(files, ENTRY, "F"), "call", definition(loc("src/a/f.lite", 8, 9), "function"))))
    files = project(b"int Main() { return F(); } int F() { return 1; }")
    first = mark(files, ENTRY, "F", 2)
    extra = {"src/cmd/app/x.lite": b"type F {}", "src/cmd/app/y.lite": b"int F(int a) { return a; }"}
    files.update(extra)
    yield Case("duplicate-files", files, ALL, 1, required=(
        use(mark(files, ENTRY, "F"), "call", definition(first, "function")),
        *(diagnostic(mark(files, file, "F"), "E0101", first) for file in extra)))


def sources():
    def single(name, text, *checks, exit=0, **kw):
        return Case(name, {MAIN: text.encode()}, exit=exit, required=checks, **kw)

    text = ("interface Readable { int Read(); } type Item : Readable { pub int Read() { return 1; } } "
            "int Get<borrow T>(T obj) where T : Readable { return obj.Read(); }")
    files = {MAIN: text.encode()}
    yield single("interface", text,
                 dict(event="Declaration", name="Read", kind="method", public=True,
                      **mark(files, MAIN, "Read", 2)),
                 *(use(mark(files, MAIN, "Readable", i), "type", definition(mark(files, MAIN, "Readable"), "interface"))
                   for i in (2, 3)),
                 *(use(mark(files, MAIN, "T", i), "type", definition(mark(files, MAIN, "T"), "type_parameter"))
                   for i in (2, 3)))
    yield single("collections", "int Main() { let n = 1; let d = Dictionary<int,int> { n:n }; "
                 "let t = Dictionary { ..d }; let s = Set { n }; return t[n]; }",
                 dict(event="Use", role="construct", definition=dict(builtin="Dictionary")),
                 dict(event="Use", role="construct", definition=dict(builtin="Set")))
    yield single("moves", "void Take(move int x) {} void Fill(mut int x) {} int Main() { "
                 "var n = 1; n = 2; Fill(mut n); Take(move n); return 0; }",
                 dict(event="Use", role="write", state="resolved"), dict(event="Use", role="move", state="resolved"))
    yield single("fields", "type Pair { int A; int B; } int Main() { let p = Pair(1, 2); "
                 "let q = p with { A = p.B }; let Pair { A: x, B: _ } = q; return x; }",
                 dict(event="Use", role="field", state="deferred", reason="receiver_type"),
                 dict(event="Use", role="construct", state="resolved"),
                 forbidden=(dict(event="Declaration", name="_"),))
    text = '\ufeff// x💡\r\nint Main() { let x = 1; print($"x{(x)}"); return x; }\r\n'
    files = {MAIN: text.encode()}
    yield single("hole", text, *(use(mark(files, MAIN, "x", i), "read",
                                     definition(mark(files, MAIN, "x", 2), "local")) for i in (4, 5)),
                 dict(event="Summary", uses=4))
    text = "int Score() { return 42; } int Main() { let Score = 5; return Score(); }"
    files = {MAIN: text.encode()}
    yield single("no-fallback", text, use(mark(files, MAIN, "Score", 3), "call",
                                          definition(mark(files, MAIN, "Score", 2), "local")))
    yield single("siblings", "int Main() { if (true) { let x = 1; return x; } else { let x = 2; return x; } }",
                 dict(event="Summary", declarations=3, scopes=3, uses=3))
    text = ("int Main() { let a = a; if (let b = Some(1)) { return b; } else { print(b); } "
            "foreach (let c in [1]) { print(c); } return c; }")
    files = {MAIN: text.encode()}
    # 'c' in foreach is not an identifier.
    yield single("lifetime", text, *(diagnostic(mark(files, MAIN, word, i), "E0103")
                                     for word, i in (("a", 3), ("b", 3), ("c", 4))), exit=1)
    yield single("arms", "enum Tag { A(int), B(int) } int F(Tag t) { return match (t) { "
                 "Tag.A(x) => x, Tag.B(x) => { yield x; } }; }",
                 dict(event="Scope", kind="arm"), dict(event="Use", role="variant", state="resolved"),
                 dict(event="Summary", scopes=3))
    yield single("recovery", "int Main() { return 1 + ; } int Good() { return other; }",
                 diagnostic(loc(MAIN, 24, 25), "E0005", recovery="error_node"),
                 dict(event="Diagnostic", code="E0103"), dict(event="Declaration", name="Good"), exit=1)
    yield single("deep", "int Main() { return " + "(" * 2048 + "1" + ")" * 2048 + "; }",
                 dict(event="Diagnostic", code="E0006"), exit=1)
    yield single("no-progress", "int Main(,,) { let = ; if ( ) { return + ; }} } }", exit=1)
    # Reduced from no-progress. Keep the parser recovery action and secondary
    # locations in the comparison, even where names v1 does not specify their value.
    yield single("bad-prefix", "int F(){return+;}",
                 dict(event="Diagnostic", code="E0005", **loc(MAIN, 14, 15)), exit=1)
    yield single("missing-close", "int F(){",
                 dict(event="Diagnostic", code="E0005", recovery="insert_missing_token",
                      **loc(MAIN, 8, 8)), exit=1)
    yield single("truncate", "int Main() {" + "let = ; " * 220 + "}", exit=1, truncated=True)
    for size in (1, 31, 257):
        binds = " ".join(f"let v{i} = v{i-1};" for i in range(1, size))
        yield single(f"chain-{size}", "int Main() { let v0 = 42; " + binds + f" return v{size-1}; }}",
                     dict(event="Summary", declarations=size + 1, uses=size + 1, deferred=0))


def lambdas():
    # The list and the two references inside the block have the same external
    # declarations. The block shares its Lambda scope with the parameter.
    expr = "[limit, mut total] (item) => { total += item + limit; }"
    body = "{ var total: int = 0; Each(" + expr + "); return total; }"
    for project in (False, True):
        file = ENTRY if project else MAIN
        files = {file: ("\ufeff// 💡\r\nint Run(int limit, borrow mut fn(int) -> void Each) " + body).encode()}
        if project:
            files["lite.toml"] = ONE
        m = Manual(files)
        if project:
            m.module("cmd.app", [file], "app")
        else:
            m.module("main", [file])

        def at(token, number=1):
            return mark(files, file, token, number)

        outer, inner = at(body), at(expr)
        m.scope(outer)
        m.add(dict(event="Scope", **inner, kind="function", parent=outer))
        m.declare(at("Run"), "function", "Run")
        limit = m.declare(at("limit"), "parameter", "limit", outer)
        each = m.declare(at("Each"), "parameter", "Each", outer)
        total = m.declare(at("total"), "local", "total", outer)
        item = m.declare(at("item"), "parameter", "item", inner)
        for number in range(1, 5):
            m.add(use(at("int", number), "type", "int"))
        m.add(use(at("void"), "type", "void"))
        m.add(use(at("Each", 2), "call", each))
        for number in (2, 3):
            m.add(use(at("limit", number), "read", limit))
            m.add(use(at("total", number), "write", total))
        m.add(use(at("item", 2), "read", item))
        m.add(use(at("total", 4), "read", total))
        yield m.finish("v05-capture-" + ("project" if project else "file"),
                       (1, 1, 2, 5, 12, 0, 0), ALL if project else (MAIN,))

    # Omission is a checker error. Names v1 must still expose the outer binding.
    for label, head in (("explicit", "[limit] x"), ("omitted", "x"), ("shadow", "limit")):
        shadow = label == "shadow"
        expr = head + (" => limit" if shadow else " => x + limit")
        body = "{ let fn: fn(int) -> int = " + expr + "; return fn(limit); }"
        files = {MAIN: ("int Run(int limit) " + body).encode()}

        def at(token, number=1):
            return mark(files, MAIN, token, number)

        m = Manual(files)
        m.module("main", [MAIN])
        inner, outer = at(expr), at(body)
        m.scope(outer)
        m.add(dict(event="Scope", **inner, kind="function", parent=outer))
        m.declare(at("Run"), "function", "Run")
        limit = m.declare(at("limit"), "parameter", "limit", outer)
        fn = m.declare(at("fn"), "local", "fn", outer)
        for number in range(1, 5):
            m.add(use(at("int", number), "type", "int"))
        if shadow:
            m.declare(at("limit", 2), "parameter", "limit", inner)
            m.add(diagnostic(at("limit", 2), "E1401", at("limit")))
        else:
            x = m.declare(at("x"), "parameter", "x", inner)
            m.add(use(at("x", 2), "read", x))
        for number in {"explicit": (2, 3, 4), "omitted": (2, 3), "shadow": (3, 4)}[label]:
            m.add(use(at("limit", number), "read", limit))
        m.add(use(at("fn", 3), "call", fn))
        uses = {"explicit": 9, "omitted": 8, "shadow": 7}[label]
        yield m.finish("v05-" + label, (1, 1, 2, 4, uses, 0, int(shadow)))

    files = {MAIN: b"void Run() { let f = [missing] (x) => x; return x; }"}
    yield Case("v05-no-leak", files, exit=1, required=(
        diagnostic(mark(files, MAIN, "missing"), "E0103"),
        diagnostic(mark(files, MAIN, "x", 3), "E0103"),
        use(mark(files, MAIN, "x", 2), "read", definition(mark(files, MAIN, "x"), "parameter")),
        dict(event="Summary", errors=2)))


def generic_names():
    contract = "interface Sink<T> where T : Key { void Emit(T value); }"
    body = "{ return dst.Map<U>(arg); }"
    method = "U Pick<U, borrow S>(S dst, U arg) where S : Sink<V> " + body
    owner = "type Box<V> : Sink<V> { " + method + " }"
    files = {MAIN: (contract + "\n" + owner).encode()}

    def at(token, number=1):
        return mark(files, MAIN, token, number)

    m = Manual(files)
    m.module("main", [MAIN])
    m.scope(at(body))
    sink = m.declare(at("Sink"), "interface", "Sink")
    t = m.declare(at("T"), "type_parameter", "T", at(contract))
    m.declare(at("Emit"), "method", "Emit", at(contract), public=True)
    m.declare(at("value"), "parameter", "value", at("void Emit(T value);"))
    m.declare(at("Box"), "type", "Box")
    v = m.declare(at("V"), "type_parameter", "V", at(owner))
    m.declare(at("Pick"), "method", "Pick", at(owner))
    u = m.declare(at("U", 2), "type_parameter", "U", at(method))
    # Two preceding Sink tokens start with S.
    s = m.declare(at("S", 3), "type_parameter", "S", at(method))
    dst = m.declare(at("dst"), "parameter", "dst", at(body))
    arg = m.declare(at("arg"), "parameter", "arg", at(body))
    for spelling, target, occurrences in (("T", t, (2, 3)), ("Key", "Key", (1,)), ("void", "void", (1,)),
                                          ("Sink", sink, (2, 3)), ("V", v, (2, 3)), ("U", u, (1, 3, 4)),
                                          ("S", s, (4, 5))):
        for n in occurrences:
            m.add(use(at(spelling, n), "type", target))
    m.add(use(at("dst", 2), "read", dst))
    m.add(use(at("Map"), "call", reason="receiver_type"))
    m.add(use(at("arg", 2), "read", arg))
    yield m.finish("v05-method", (1, 1, 1, 11, 16, 1, 0))

    # Equal-length alias switches must change the referenced definition, even
    # when its name and its byte coordinates within the defining file agree.
    for module in ("left", "east", "hide"):
        files = {"lite.toml": ONE, ENTRY: (
            f"import {module} as api;\nvoid Run(borrow fn(api.Tag) -> int throws api.Fail cb) "
            "{ let id: fn(api.Tag) -> api.Tag = x => x; }").encode()}
        for path in ("left", "east", "hide"):
            files[f"src/{path}/defs.lite"] = ((b"    " if path == "hide" else b"pub ") +
                                              b"type Tag {} pub type Fail {}")
        file = f"src/{module}/defs.lite"
        private = module == "hide"
        checks = [dict(event="Module", module=module, files=[file], targets=["app"]),
                  use(mark(files, ENTRY, "Fail"), "type", definition(mark(files, file, "Fail"), "type")),
                  dict(event="Summary", modules=2, files=2, errors=3 if private else 0)]
        for n in (1, 2, 3, 4):
            checks.append(use(mark(files, ENTRY, "api", n + 1), "qualifier",
                              definition(mark(files, ENTRY, "api"), "alias")))
        tag = mark(files, file, "Tag")
        for n in (1, 2, 3):
            ref = mark(files, ENTRY, "Tag", n)
            checks.append(use(ref, "type", definition(tag, "type"), "private" if private else None))
            if private:
                checks.append(diagnostic(ref, "E0604", tag))
        yield Case("v05-alias-" + module, files, ALL, int(private), required=tuple(checks))


V04 = ROOT / "tests/fixtures/v04"
OLD_TARGETS = ("lexer", "parser", "resolver")
TARGETS = ("checker", "lexer", "lite", "native", "parser", "resolver")


def selfhost(project, *, frozen=False, prefix=""):
    files = {"lite.toml": project.read_bytes()}
    files.update({p.relative_to(project.parent).as_posix(): p.read_bytes()
                  for p in sorted((project.parent / "src").rglob("*.lite"))})
    entries = tomllib.loads(files["lite.toml"].decode("utf-8-sig"))["targets"]
    targets = sorted(entries)
    expected = OLD_TARGETS if frozen else TARGETS
    if entries != {name: "cmd." + name for name in expected}:
        raise ValueError(f"{project} expected targets {expected}, got {entries}")
    for target in [*targets, "all"]:
        selected = targets if target == "all" else [target]
        args = ALL if target == "all" else PROJECT + ("--target", target)
        checks = [dict(event="Declaration", module=entries[name], file=f"src/cmd/{name}/main.lite",
                       name="Main", kind="function", targets=[name]) for name in selected]
        checks.extend((dict(event="Declaration", module="syntax.scanner", kind="function", name="Next",
                           targets=selected), dict(event="Module", module="std.io", targets=selected)))
        if frozen and target == "all":
            # Published v0.4.0 figures. Never apply these to the moving source tree.
            checks.append(dict(event="Summary", files=31, modules=17, scopes=1389,
                               declarations=2242, uses=12131, deferred=2407))
        yield Case(prefix + "selfhost-" + target, files, args, required=tuple(checks))


def cases(project, *, v04=False):
    yield from local_cases()
    yield from homonyms()
    yield from aliases()
    yield from projects()
    yield from sources()
    std = ("ascii", "identity", "io", "env", "path", "fs")
    yield Case("stdlib", {MAIN: ("".join(f"import std.{s};\n" for s in std) +
                                 "int Main() { return identity.Next(); }").encode()},
               required=tuple(dict(event="Module", module="std." + s, files=["std." + s]) for s in std))
    old = {p.name: p.read_bytes() for p in (ROOT / "tests/fixtures/v03/selfhost").glob("*.lite")}
    for entry in ("lexer", "parser"):
        yield Case("legacy-" + entry, old, (entry + ".lite",), required=(
            dict(event="Declaration", module=entry, kind="function", name="Main"),
            dict(event="Declaration", module="scanner", kind="function", name="Next")))
    yield from selfhost(V04 / "selfhost/lite.toml", frozen=True, prefix="" if v04 else "v04-")
    if not v04:
        yield Case("v06-stdlib", {MAIN: b"import std.binary;\nimport std.process;\nint Main() { return 0; }"},
                   required=tuple(dict(event="Module", module=s, files=[s])
                                  for s in ("std.binary", "std.process")))
        yield from lambdas()
        yield from generic_names()
        files = {MAIN: (V04 / "controls/sample.lite").read_bytes()}
        limit = definition(mark(files, MAIN, "limit"), "local")
        yield Case("v05-batch", files, required=(
            use(mark(files, MAIN, "limit", 2), "read", limit),
            use(mark(files, MAIN, "limit", 3), "read", limit),
            use(mark(files, MAIN, "ReportTo", 2), "call", reason="receiver_type"),
            use(mark(files, MAIN, "Report", 4), "call", reason="receiver_type")))
        yield from selfhost(project)
