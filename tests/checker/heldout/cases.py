"""Independent variants. All coordinates come from the authored source bytes."""


def span(source, needle, file="main.lite", *, after=""):
    start = source.index(needle.encode(), source.index(after.encode()) + len(after.encode()))
    return dict(file=file, start=start, end=start + len(needle.encode()))


def cases():
    # The same expression moves in byte space across edits. Its declaration does not.
    prefix = """// 取值 · λ
type Cell<T> {
    T Item;
    T Fetch() { return this.Item; }
}
"""
    for name, edit, bad in [
        ("utf8", "", None),
        ("neighbor", "int Spare() { return false; }\n", "false"),
        ("recovery", "int Lost() { return 23 }\n", "}"),
    ]:
        src = (prefix + edit + """int Main() {
    let item = Cell<byte>(b'2');
    return item.Fetch();
}
""").replace("\n", "\r\n").encode()
        call = span(src, "item.Fetch()")
        decl = dict(**span(src, "Fetch"), module="main", kind="method")
        rows = [
            dict(event="Binding", **span(src, "Fetch", after="item."), role="call",
                 declaration=decl, status="known"),
            dict(event="Call", **call, declaration=decl, receiver_type="Cell<byte>",
                 owner_arguments=["byte"], type_arguments=[], valid=True, result_type="byte"),
            dict(event="Conversion", **call, role="return", kind="numeric_widening",
                 **{"from": "byte", "to": "int"}),
        ]
        if bad == "false":
            rows.append(dict(event="Diagnostic", **span(src, bad), code="E0104"))
        if bad == "}":
            rows.append({"event": "Diagnostic", **span(src, "23 }"), "code": "E0005", "$within": True})
        yield name, src, rows, {}

    for order in ("North, East", "East, North"):
        src = f"""interface North {{ int Unit(); }}
interface East {{ int Unit(); }}
type Dial : North, East {{ pub int Unit() {{ return 7; }} }}
int Sample<P>(P p) where P : {order} {{ return p.Unit(); }}
int Main() {{ return Sample(Dial()) + Sample(Dial()); }}
""".encode()
        defs = [dict(**span(src, "Unit", after=owner), module="main", kind="method")
                for owner in ("North", "East", "pub")]
        yield "compass_" + order[0].lower(), src, [
            dict(event="Binding", **span(src, "Unit", after="p."), role="call",
                 declaration=None, contracts=defs[:2], status="known"),
            dict(event="Call", **span(src, "p.Unit()"), contracts=defs[:2], valid=True),
            dict(event="CallEdge", **span(src, "p.Unit()"), declaration=defs[2],
                 caller_arguments=["Dial"], kind="dispatch"),
            dict(event="Instance", **span(src, "Sample"), type_arguments=["Dial"]),
        ], {}

    for t, literal in (("int", "86"), ("byte", "b'V'")):
        src = f"""type Token<T> {{
    T Tag;
    U Select<U>(U value) {{ return value; }}
}}
int Main() {{
    let key = Token<string>("id");
    return key.Select<{t}>({literal});
}}
""".encode()
        call = span(src, f"key.Select<{t}>({literal})")
        args = dict(receiver_type="Token<string>", owner_arguments=["string"], type_arguments=[t])
        rows = [dict(event="Call", **call, **args, valid=True, result_type=t),
                dict(event="Instance", **span(src, "Select"), **args),
                dict(event="CallEdge", **call, arguments=["string", t])]
        if t == "byte":
            rows.append(dict(event="Conversion", **call, kind="numeric_widening", role="return"))
        yield "two_arguments_" + t, src, rows, {}

    src = b"""int Scale(int n, borrow fn(int) -> int step) { return step(n); }
int Main() {
    let delta = 3;
    let fn: fn(int) -> int = x => x * 2;
    return Scale(fn(17), [delta] x => x + delta);
}
"""
    yield "fn_and_capture", src, [
        dict(event="Call", **span(src, "fn(17)"), result_type="int", valid=True),
        dict(event="Capture", **span(src, "delta", after="["), mode="read",
             declaration=dict(**span(src, "delta"), kind="local"),
             **{"lambda": span(src, "[delta] x => x + delta")}),
        dict(event="CallEdge", **span(src, "step(n)"), kind="indirect",
             declaration=dict(**span(src, "[delta] x => x + delta"), kind="lambda")),
    ], {}

    src = b"""int Main() {
    var stack = ListBuilder<int>();
    stack.Add(8);
    stack.Add(stack.Count + stack.Count);
    return stack[1];
}
"""
    at = span(src, "stack", after="Add(8);")
    yield "double_read", src, [
        dict(event="Access", **at, path="stack", mode="reserve"),
        dict(event="Access", **at, path="stack", mode="activate"),
        dict(event="Expression", **span(src, "stack.Count + stack.Count"), type="int"),
    ], {"ordered": ["Access"]}

    src = b"""T Merge<T>(T x, T y) { return y; }
int Main() { return Merge(311, b'R'); }
"""
    yield "bad_merge", src, [
        dict(event="Diagnostic", **span(src, "b'R'"), code="E1002", related=[span(src, "311")]),
        dict(event="Call", **span(src, "Merge(311, b'R')"), valid=False),
    ], {"absent": [dict(event="CallEdge", **span(src, "Merge(311, b'R')"))]}

    src = b"""int Measure(int n) { return n; }
int Main() { return Measure(unknown.Size); }
"""
    yield "blocked_member", src, [
        dict(event="Diagnostic", **span(src, "unknown"), code="E0103"),
        dict(event="Binding", **span(src, "Size"), role="read", status="blocked",
             reason="receiver_type", declaration=None),
        dict(event="Declaration", **span(src, "Measure"), kind="function", type="int"),
    ], {}

    src = b"// \xff\nint Main() { return 9; }\n"
    yield "encoding", src, [dict(event="Diagnostic", file="main.lite", start=3, end=4, code="E0000")], {}
