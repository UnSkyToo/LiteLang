"""Handwritten additions to the v1 corpus. Each literal marks original source bytes."""


def cases(v1):
    node, exact, name, typ = v1["node"], v1["exact"], v1["name"], v1["typ"]
    function, integer, call = v1["function"], v1["integer"], v1["call"]

    yield exact("v2/import", "\ufeff// 模块💡\r\n",
                ("import", node("Import", "import syntax.ast;", text="syntax.ast")), "\r\n",
                ("import", node("Import", "import syntax.scanner as ", ("alias", name("scan")),
                                ";", text="syntax.scanner")), "\r\n")
    yield exact("v2/trivia", ("import", node(
        "Import", "import syntax // as hidden\r\n . ast as ", ("alias", name("tree")), ";",
        text="syntax.ast")), "\r\n", ("decl", node(
            "Function", ("return", typ("void")), " ", ("name", name("Walk")), "<",
            ("type_param", node("Name", "borrow // T\r\n  S", text="S", mode="borrow")), ">() ",
            ("constraint", node("Constraint", "where ", ("parameter", name("S")), " : ",
                                ("bound", node("Name", "tree . // Sink\r\n Sink", text="tree.Sink")))),
            " ", ("body", node("Block", "{}")))))

    def parameter(t, n, mode="read"):
        prefix = "" if mode == "read" else mode + " "
        return "param", node("Parameter", prefix, ("type", typ(t)), " ", ("name", name(n)), mode=mode)

    def constraint(n, *bounds):
        parts = ["where ", ("parameter", name(n)), " : ", ("bound", name(bounds[0]))]
        for bound in bounds[1:]:
            parts.extend([", ", ("bound", name(bound))])
        return "constraint", node("Constraint", *parts)

    signature = node("Function", "mut ", ("return", typ("void")), " ", ("name", name("Report")),
                     "(", parameter("ast.Diagnostic", "d"), ") throws ", ("throws", typ("Failure")),
                     ";", flags=["mut"])
    reader = node("Function", ("return", node("OptionalType", ("inner", typ("int")), "?")),
                  " ", ("name", name("Read")), "();")
    yield exact("v2/interface", ("decl", node(
        "Interface", "pub interface ", ("name", name("Sink")), " {\n    ", ("member", signature),
        "\n    ", ("member", reader), "\n}", flags=["pub"])))
    yield exact("v2/implements", ("decl", node(
        "TypeDecl", "pub key type ", ("name", name("Box")), "<", ("type_param", name("T")), "> : ",
        ("implements", name("api.Named")), ", ", ("implements", name("Sized")), " ",
        constraint("T", "Key", "api.Named"), " { ",
        ("member", node("Field", ("type", typ("T")), " ", ("name", name("Key")), ";")), " }",
        flags=["pub", "key"])))
    yield exact("v2/key-enum", ("decl", node(
        "EnumDecl", "pub key enum ", ("name", name("Id")), "<", ("type_param", name("T")), "> ",
        constraint("T", "Key"), " { ",
        ("variant", node("Variant", ("name", name("Value")), "(", ("payload", typ("T")), ")")),
        ", ", ("variant", node("Variant", ("name", name("Empty")))), " }", flags=["pub", "key"])))
    yield exact("v2/borrow", ("decl", node(
        "Function", "pub ", ("return", typ("void")), " ", ("name", name("Send")), "<",
        ("type_param", name("T")), ", ", ("type_param", node("Name", "borrow S", text="S", mode="borrow")),
        ">(", parameter("S", "sink", "mut"), ", ", parameter("T", "key"), ") throws ",
        ("throws", typ("Failure")), "\r\n    ", constraint("S", "api.Sink", "Named"), "\r\n    ",
        constraint("T", "Equatable"), " ", ("body", node("Block", "{}")), flags=["pub"])))
    method = node("Member", ("target", name("b")), ".", ("name", name("Set")))
    yield exact("v2/contextual-words", ("decl", node(
        "Function", ("return", typ("int")), " ", ("name", name("where")), "(",
        parameter("int", "as"), ", ", parameter("int", "borrow"), ") ",
        ("body", node("Block", "{ ", ("stmt", node(
            "Bind", "let ", ("name", name("key")), " = ", ("value", name("as")), ";", op="let")),
            " ", ("stmt", node("Return", "return ", ("value", call(method, name("key"), name("borrow"))),
                                ";")), " }")))))
    yield exact("v2/plain-borrow", ("decl", node(
        "Function", ("return", typ("void")), " ", ("name", name("Run")), "<",
        ("type_param", name("borrow")), ">(", parameter("borrow", "arg"), ") ",
        ("body", node("Block", "{}")))))

    def spread(source):
        return "item", node("Spread", "..", ("value", source))

    def pair(key, value):
        return "item", node("Pair", ("key", key), ": ", ("value", value))

    sliced = node("Slice", ("target", name("xs")), "[", ("start", integer("1")), "..",
                  ("end", node("FromEnd", "^", ("value", integer("2")))), "]")
    yield exact("v2/list-spread", function(node(
        "List", "[", ("item", integer("0")), ", ", spread(sliced), ", ", spread(call(name("Tail"))), ",]")))
    nested = node("Type", "List<", ("arg", node("Type", "Option<", ("arg", typ("int")), ">",
                                               text="Option")), ">", text="List")
    for kind in ("Dictionary", "DictionaryBuilder", "Set", "SetBuilder"):
        dictionary = kind.startswith("Dictionary")
        explicit = ["<", ("type_arg", typ("string"))]
        if dictionary:
            explicit.extend([", ", ("type_arg", nested)])
        explicit.append(">")
        key = node("String", '"键💡"', value="键💡")
        entry = pair(key, call(name("Values"))) if dictionary else ("item", key)
        for label, args in (("explicit", explicit), ("inferred", [])):
            value = node("Collection", kind, *args, " { ", entry, ", ", spread(name("extra")), ", }",
                         text=kind)
            yield exact(f"v2/{kind}/{label}", function(value))
    yield exact("v2/empty-block", function(node(
        "Collection", "Set<", ("type_arg", typ("int")), "> {}", text="Set")))
    yield exact("v2/empty-call", function(call(node("Name", "Set<", ("arg", typ("int")), ">", text="Set"))))
    yield exact("v2/nested", function(node(
        "Collection", "Dictionary { ", pair(name("key"), node(
            "Collection", "Set { ", spread(name("values")), " }", text="Set")), " }", text="Dictionary")))

    # Insertion leaves the delimiter for its enclosing statement. The later
    # declaration is part of the oracle, even when the first one is damaged.
    after = ("decl", node("Function", ("return", typ("void")), " ", ("name", name("After")),
                          "() ", ("body", node("Block", "{}"))))
    rejected = "import syntax.ast as ;"
    at = rejected.index(";")
    yield exact("v2/missing-alias", ("import", node("ErrorDecl", rejected, code="E0005")), " ",
                ("import", node("Import", "import std.io;", text="std.io")), " ", after,
                diagnostics=[dict(code="E0005", start=at, end=at + 1, found=";", expected=["identifier"],
                                  recovery="synchronize", skipped=dict(start=0, end=len(rejected)))])
    for label, broken, symbol in (
        ("list", node("List", "[", spread(name("xs"))), "]"),
        ("set", node("Collection", "Set { ", spread(name("xs")), text="Set"), "}"),
    ):
        case = exact(f"v2/missing-{label}-close", function(broken), " ", after)
        at = case.data.index(b";")
        case.exit = 1
        case.diagnostics = [v1["insertion"](at, symbol, at, ";")]
        yield case
    bad = node("Function", ("return", typ("void")), " ", ("name", name("Log")), "(",
               parameter("int", "n"), ";")
    interface = node("Interface", "interface ", ("name", name("Sink")), " { ", ("member", bad), " }")
    at = interface[0].index(b";")
    yield exact("v2/broken-interface", ("decl", interface), " ", after,
                diagnostics=[v1["insertion"](at, ")", at, ";")])
    incomplete = node("Interface", "interface ", ("name", name("Source")), " { ", ("member", reader))
    at = len(incomplete[0])
    yield exact("v2/missing-interface-close", ("decl", incomplete), "\r\n",
                ("decl", node("Function", "pub ", ("return", typ("void")), " ", ("name", name("After")),
                              "() ", ("body", node("Block", "{}")), flags=["pub"])),
                diagnostics=[v1["insertion"](at, "}", at + 2, "pub")])
    # Without pub the next declaration resembles a signature until its body.
    log = node("Function", ("return", typ("void")), " ", ("name", name("Log")), "();")
    incomplete = node("Interface", "interface ", ("name", name("Sink")), " { ", ("member", log))
    at = len(incomplete[0])
    yield exact("v2/missing-close-private", ("decl", incomplete), " ", after,
                diagnostics=[v1["insertion"](at, "}", at + 1, "void")])
    bad_param = node("Function", ("return", typ("void")), " ", ("name", name("Log")), "(",
                     parameter("int", "n"), ",", ("param", node("ErrorType", code="E0005")), ", ",
                     parameter("int", "m"), ");")
    interface = node("Interface", "interface ", ("name", name("Sink")), " { ", ("member", bad_param),
                     " ", ("member", reader), " }")
    at = interface[0].index(b",,") + 1
    yield exact("v2/missing-interface-parameter", ("decl", interface), " ", after,
                diagnostics=[dict(code="E0005", start=at, end=at + 1, found=",", expected=["type"],
                                  recovery="synchronize", skipped=dict(start=at, end=at))])

    # Outside a free function only the modifier is skipped. X remains a plain
    # type parameter, with no mode or ErrorType in its place.
    record = node("TypeDecl", "type ", ("name", name("T")), "<borrow ", ("type_param", name("X")), "> {}")
    enum = node("EnumDecl", "enum ", ("name", name("E")), "<", ("type_param", name("A")),
                ", borrow // 参数\r\n ", ("type_param", name("X")), "> { ",
                ("variant", node("Variant", ("name", name("V")), "(", ("payload", typ("X")), ")")), " }")
    method = node("Function", ("return", typ("void")), " ", ("name", name("M")), "<borrow ",
                  ("type_param", name("X")), ">(", parameter("X", "x"), ") ", ("body", node("Block", "{}")))
    owner = node("TypeDecl", "type ", ("name", name("T")), " { ", ("member", method), " }")
    for label, decl in (("record", record), ("enum", enum), ("method", owner)):
        at = decl[0].index(b"borrow")
        end = at + len(b"borrow")
        yield exact(f"v2/borrow-on-{label}", ("decl", decl), " ", after,
                    diagnostics=[dict(code="E1503", start=at, end=end, recovery="synchronize",
                                      skipped=dict(start=at, end=end))])

    # Skip the whole invalid item, leaving the comma or closing brace to the
    # collection. The surrounding binding and subsequent function survive.
    for label, kind, rejected, tail in (
        ("pair-in-set", "Set", "1: 2", ()),
        ("pair-in-set-builder", "SetBuilder", "1: F(2,3)", (", ", ("item", integer("4")))),
        ("extra-colon", "Dictionary", "1: 2: 3", (", ", pair(integer("4"), integer("5")))),
    ):
        value = node("Collection", kind, " {", ("item", node("ErrorExpr", rejected, code="E0005")),
                     *tail, "}", text=kind)
        bind = node("Bind", "let ", ("name", name("s")), " = ", ("value", value), ";", op="let")
        f = node("Function", ("return", typ("void")), " ", ("name", name("F")), "() ",
                 ("body", node("Block", "{ ", ("stmt", bind), " }")))
        raw = rejected.encode()
        start = f[0].index(raw)
        at = start + raw.rindex(b":")
        yield exact(f"v2/{label}", ("decl", f), " ", after,
                    diagnostics=[dict(code="E0005", start=at, end=at + 1, expected=[","], found=":",
                                      recovery="synchronize", skipped=dict(start=start, end=start + len(raw)))])

    gap = node("ErrorExpr", code="E0005")
    value = node("Collection", "Dictionary { ", pair(name("key"), gap), ", ", spread(name("base")),
                 " }", text="Dictionary")
    at = len(b"int Main() { return ") + value[0].index(b",")
    yield exact("v2/missing-value", function(value), " ", after,
                diagnostics=[v1["expression_error"](at, ",")])
    spread_gap = node("List", "[", spread(gap), ", ", ("item", integer("1")), "]")
    at = len(b"int Main() { return [..")
    yield exact("v2/missing-spread-source", function(spread_gap), " ", after,
                diagnostics=[v1["expression_error"](at, ",")])
    broken_pair = node("Pair", ("key", name("key")), " ", ("value", integer("2")))
    value = node("Collection", "Dictionary { ", ("item", broken_pair), " }", text="Dictionary")
    at = len(b"int Main() { return Dictionary { key")
    yield exact("v2/missing-colon", function(value), " ", after,
                diagnostics=[v1["insertion"](at, ":", at + 1, "2")])
