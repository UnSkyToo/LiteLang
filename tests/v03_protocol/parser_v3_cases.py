"""Handwritten v3 trees. Only the literal-to-byte helpers come from the v1 corpus."""


def method_projection(v1, old):
    """The identical v2 input now admits a borrowed method type parameter."""
    node, name, typ = v1["node"], v1["name"], v1["typ"]
    method = node("Function", ("return", typ("void")), " ", ("name", name("M")), "<",
                  ("type_param", node("Name", "borrow X", text="X", mode="borrow")), ">(",
                  ("param", node("Parameter", ("type", typ("X")), " ", ("name", name("x")), mode="read")),
                  ") ", ("body", node("Block", "{}")))
    owner = node("TypeDecl", "type ", ("name", name("T")), " { ", ("member", method), " }")
    after = node("Function", ("return", typ("void")), " ", ("name", name("After")),
                 "() ", ("body", node("Block", "{}")))
    case = v1["exact"](old.name, ("decl", owner), " ", ("decl", after))
    if case.data != old.data:
        raise ValueError("v2 borrowed method input changed")
    return case


def cases(v1):
    node, exact, name, typ = v1["node"], v1["exact"], v1["name"], v1["typ"]
    function, integer, call, binary = v1["function"], v1["integer"], v1["call"], v1["binary"]
    Case = v1["Case"]

    def param(t, n):
        return "param", node("Parameter", ("type", t), " ", ("name", name(n)), mode="read")

    def arg(t, mode="read"):
        prefix = "" if mode == "read" else mode + " "
        return "param", node("FunctionArg", prefix, ("type", t), mode=mode)

    def binding(n, mode="read", capture=False):
        prefix = "" if mode == "read" else mode + " "
        return ("capture" if capture else "param",
                node("Capture" if capture else "LambdaParam", prefix, ("name", name(n)), mode=mode))

    def local(n, t, value, op="let"):
        return "stmt", node("Bind", op + " ", ("name", name(n)), ": ", ("annotation", t),
                            " = ", ("value", value), ";", op=op)

    def body(*statements):
        return "decl", node("Function", ("return", typ("void")), " ", ("name", name("Run")),
                            "() ", ("body", node("Block", "{ ", *statements, " }")))

    def signature(mode, *parts):
        return node("FunctionType", {"plain": "", "borrow": "borrow ", "borrow_mut": "borrow mut "}[mode],
                    "fn(", *parts, mode=mode)

    t = typ("T")
    i = typ("int")
    xs = node("Type", "List<", ("arg", i), ">", text="List")
    opt = node("OptionalType", ("inner", t), "?")
    fn = signature("plain", arg(i), ") -> ", ("return", i))
    inc = node("Lambda", binding("x"), " => ", ("body", binary(name("x"), "+", integer("1"))))
    yield exact("v3/contextual-fn", "\ufeff// 💡\r\n", body(
        local("fn", fn, inc), " ", local("n", i, call(name("fn"), integer("41")), "var")), "\r\n")
    yield exact("v3/annotated-move", body(local(
        "items", xs, node("Unary", "move ", ("operand", name("source")), op="move"), "var")))
    yield exact("v3/no-parameters", body(local(
        "get", signature("plain", ")->", ("return", i)),
        node("Lambda", "() => ", ("body", integer("42"))))))
    callback = signature("borrow_mut", arg(t), ", ", arg(typ("Dest"), "mut"), ", ", arg(typ("Buf"), "move"),
                         ") -> ", ("return", opt), " throws ", ("throws", typ("io.Failure")))
    test = signature("borrow", arg(t), ") -> ", ("return", typ("bool")))
    yield exact("v3/callback", ("decl", node(
        "Function", ("return", fn), " ", ("name", name("Map")), "<", ("type_param", name("T")), ">(",
        param(test, "include"), ", ", param(callback, "emit"), ") throws ", ("throws", typ("Error")),
        " ", ("body", node("Block", "{}")))))

    constrain = node("Constraint", "where ", ("parameter", name("T")), " : ", ("bound", name("Key")))
    emit = node("Function", "mut ", ("return", typ("void")), " ", ("name", name("Emit")),
                "(", param(t, "item"), ");", flags=["mut"])
    yield exact("v3/interface", ("decl", node(
        "Interface", "pub interface ", ("name", name("Sink")), "<", ("type_param", name("T")), "> ",
        ("constraint", constrain), " { ", ("member", emit), " }", flags=["pub"])))
    impl = node("Name", "api.Sink<", ("arg", xs), ">", text="api.Sink")
    bound = node("Name", "api . Pair<", ("arg", t), ", ", ("arg", typ("U")), ">", text="api.Pair")
    where = node("Constraint", "where ", ("parameter", name("S")), " : ", ("bound", bound), ", ",
                 ("bound", name("Named")))
    method = node("Function", ("return", typ("U")), " ", ("name", name("Pick")), "<",
                  ("type_param", name("U")), ", ", ("type_param", node(
                      "Name", "borrow // 参数\r\n S", text="S", mode="borrow")), ">(",
                  param(typ("S"), "sink"), ", ", param(typ("U"), "value"), ") ", ("constraint", where),
                  " ", ("body", node("Block", "{ ", ("stmt", node(
                      "Return", "return ", ("value", name("value")), ";")), " }")))
    yield exact("v3/implementation", ("decl", node(
        "TypeDecl", "type ", ("name", name("Box")), "<", ("type_param", name("T")), "> : ",
        ("implements", impl), " { ", ("member", method), " }")))
    member = node("Member", ("target", name("box")), ".", ("name", node(
        "Name", "Attach<", ("arg", xs), ", ", ("arg", opt), ">", text="Attach")))
    yield exact("v3/method-call", function(call(member, name("a"), name("b"))))
    size = node("Member", ("target", name("box")), ".", ("name", name("Size")))
    yield exact("v3/comparison", function(binary(binary(size, "<", name("n")), "&&",
                                                 binary(name("n"), ">", integer("0")))))

    assign = node("Assign", ("target", name("total")), " += ", ("value", name("x")), ";", op="+=")
    block = node("Block", "{ ", ("stmt", assign), " ", ("stmt", node(
        "Return", "return ", ("value", name("limit")), ";")), " }")
    closure = node("Lambda", "[", binding("limit", capture=True), ", ", binding("total", "mut", True),
                   "] (", binding("x"), ", ", binding("dst", "mut"), ", ", binding("src", "move"),
                   ") => ", ("body", block))
    yield exact("v3/captures", function(call(name("Each"), closure)))
    keep = node("Lambda", "[", binding("limit", capture=True), "] ", binding("x"), " => ",
                ("body", binary(name("x"), ">=", name("limit"))))
    yield exact("v3/interpolate", function(node("Interpolate", '$"', ("part", node(
        "String", "中->", value="中->")), "{", ("part", call(name("Count"), keep)), '}"')))
    arm = node("Arm", ("pattern", node("Pattern", "Tag.A", text="Tag.A")), " => ", ("body", inc))
    yield exact("v3/match-arrow", function(node(
        "MatchExpr", "match (", ("subject", name("tag")), ") { ", ("arm", arm), ", }")))
    # A successful scan of a possible capture list must not commit unless => follows.
    one = node("List", "[", ("item", name("x")), "]")
    rest = node("List", "[", ("item", node("Spread", "..", ("value", name("xs")))), "]")
    index = node("Index", ("target", name("a")), "[", ("index", name("i")), "]")
    sliced = node("Slice", ("target", name("a")), "[..]")
    yield exact("v3/rollback", function(call(name("F"), one, call(one, name("a")), rest, index, sliced, inc)))

    after = ("decl", node("Function", ("return", typ("void")), " ", ("name", name("After")),
                          "() ", ("body", node("Block", "{}"))))

    # A discarded sibling has its own slot and cannot lend a name or a
    # pattern to a neighbouring declaration. Commas belong to the match.
    def rejected(start, end, at, found):
        return [dict(code="E0005", start=at, end=at + 1, recovery="synchronize",
                     expected=["identifier"], found=found, skipped=dict(start=start, end=end))]

    def method(n):
        return "member", node("Function", ("return", typ("void")), " ", ("name", name(n)), "();")

    mixed = node("Interface", "interface ", ("name", name("I")), " { ", method("Good"), " ",
                 ("member", node("ErrorDecl", "void (A x);", code="E0005")), " ", method("Later"), " }")
    yield exact("v3/mixed-interface", ("decl", mixed), " ", after,
                diagnostics=rejected(27, 38, 32, "("))

    def branch(n, result):
        return "arm", node("Arm", ("pattern", node("Pattern", n, text=n)), " => ", ("body", result))

    def in_function(statement):
        return "decl", node("Function", ("return", typ("void")), " ", ("name", name("F")), "()",
                            ("body", node("Block", "{ ", ("stmt", statement), " }")))

    value = node("MatchExpr", "match(", ("subject", name("t")), ") { ", branch("A", integer("1")),
                 ", ", ("arm", node("ErrorExpr", ".no => 2", code="E0005")), ", ",
                 branch("B", integer("3")), " }")
    yield exact("v3/mixed-match", in_function(node("Return", "return ", ("value", value), ";")),
                diagnostics=rejected(36, 44, 36, "."))
    statement = node("MatchStmt", "match(", ("subject", name("t")), ") { ", branch("A", node("Block", "{}")),
                     " ", ("arm", node("ErrorStmt", ".bad => {}", code="E0005")), " ",
                     branch("B", node("Block", "{}")), " }")
    yield exact("v3/mixed-match-statement", in_function(statement), diagnostics=rejected(29, 39, 29, "."))

    broken = node("Lambda", binding("x"), " => ", ("body", node("ErrorExpr", code="E0005")))
    case = exact("v3/two-errors", body(local("a", fn, broken), " ", local("b", fn, broken)), "\r\n", after)
    case.exit = 1
    case.diagnostics = [v1["expression_error"](pos) for pos, c in enumerate(case.data) if c == ord(";")]
    yield case
    missing = node("Block", "{ ", ("stmt", node("Return", "return ", ("value", integer("42")), ";")))
    prefix = node("Function", ("return", fn), " ", ("name", name("Make")), "() ", ("body", missing))
    at = len(prefix[0])
    yield exact("v3/eof", ("decl", prefix), "  \r\n", diagnostics=[v1["insertion"](at, "}", at + 4, "EOF")])
    bad_call = node("Call", ("target", name("Map")), "(", ("arg", node("Argument", ("value", inc), mode="read")))
    case = exact("v3/missing-close", function(bad_call), "\n", after)
    at = case.data.index(b";")
    case.exit = 1
    case.diagnostics = [v1["insertion"](at, ")", at, ";")]
    yield case
    # A missing signature delimiter is inserted after int, before trivia.
    incomplete = signature("borrow", arg(i), "  -> ", ("return", i))
    run = node("Function", ("return", typ("void")), " ", ("name", name("Use")), "(",
               param(incomplete, "cb"), ") ", ("body", node("Block", "{}")))
    arrow = run[0].index(b"->")
    yield exact("v3/signature-close", ("decl", run), " ", after,
                diagnostics=[v1["insertion"](arrow - 2, ")", arrow, "->")])
    for label, damaged in (
        ("bad-capture", b"void F() { Call([mut ] (x) => x); }"),
        ("bad-constraint", b"void F<S>() where S : Sink<,> {}"),
        ("bad-signature", b"void F(fn(int) - > int f) {}"),
    ):
        # The two empty type slots on either side of the comma are distinct.
        # Neither the rejected capture trial nor a split arrow adds a second cause.
        markers = {"bad-capture": [b"mut"], "bad-constraint": [b",", b">"], "bad-signature": [b"-"]}
        errors = [dict(code="E0005", start=damaged.rindex(token), end=damaged.rindex(token) + len(token),
                       found=token.decode()) for token in markers[label]]
        yield Case("v3/" + label, damaged + b"\nvoid After() {}", 1, diagnostics=errors,
                   required=(dict(kind="Name", text="After", role="name", start=len(damaged) + 6),))
    raw = b"void F(fn() -> int f) {} // "
    yield Case("v3/encoding", raw + b"\xf0\x9f", 1, nodes=[],
               diagnostics=[dict(code="E0000", start=len(raw), end=len(raw) + 2, recovery="stop")])
    for label, deep in (("lambdas", b"void F() { return " + b"x => " * 256 + b"x; }"),
                        ("functions", b"fn() -> " * 256 + b"int F() {}")):
        yield Case("v3/deep-" + label, b"void Before() {} " + deep, 1,
                   required=(dict(kind="File", children=1), dict(kind="Name", text="Before")),
                   diagnostics=[dict(code="E0006", recovery="stop")])
