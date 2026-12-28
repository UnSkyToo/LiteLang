"""Lexer v1 additions. Bare strings are trivia, tuples mark one expected token."""


def cases():
    def marked(label, *parts):
        data = bytearray()
        events = []
        for part in parts:
            if isinstance(part, str):
                data.extend(part.encode())
                continue
            kind, raw, *value = part
            start = len(data)
            data.extend(raw.encode())
            row = dict(kind=kind, start=start, end=len(data))
            if value:
                row["value" if kind != "Error" else "code"] = value[0]
            events.append(row)
        if events[-1]["kind"] != "Error":
            events.append(dict(kind="Eof", start=len(data), end=len(data)))
        return "v05/" + label, bytes(data), events

    arrow = ("Symbol", "->")
    fn = ("Word", "fn")
    yield marked("longest", ("Symbol", "-"), arrow, ("Symbol", ">"), " ", ("Symbol", "=>"),
                 arrow, ("Symbol", "-="), ("Symbol", ">"), arrow)
    yield marked("separated", ("Symbol", "-"), " ", ("Symbol", ">"), "\t", ("Symbol", "-"),
                 "// -> 💡\r\n", ("Symbol", ">"), " // ->")
    yield marked("signature", "\ufeff// 函数\r\n", ("Word", "let"), " ", fn, ("Symbol", ":"),
                 " ", ("Word", "borrow"), " ", ("Word", "mut"), " ", fn, ("Symbol", "("),
                 ("Word", "T"), ("Symbol", ")"), arrow, ("Word", "bool"), " ", ("Symbol", "="),
                 " ", ("Symbol", "["), ("Word", "x"), ("Symbol", "]"), " ", ("Word", "y"),
                 ("Symbol", "=>"), ("Word", "y"), ("Symbol", ">="), ("Word", "x"), ("Symbol", ";"))
    yield marked("string", ("StringStart", '"'), ("Text", "-> => - >", "-> => - >"),
                 ("StringEnd", '"'), arrow)
    yield marked("hole", ("InterpolatedStart", '$"'), ("Text", "中->", "中->"),
                 ("HoleStart", "{"), fn, ("Symbol", "("), ("Symbol", ")"), arrow,
                 ("Word", "int"), ("HoleEnd", "}"), ("Text", "->💡", "->💡"), ("StringEnd", '"'))
    yield marked("bad-after-arrow", fn, arrow, ("Error", "💡", "E0001"))
    yield "v05/invalid-encoding", b"fn()->int // \xf0\x9f", [dict(kind="Error", start=13, end=15, code="E0000")]
