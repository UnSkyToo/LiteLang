"""Handwritten source and v1 expectations. No parser, scanner or executable imports."""

from dataclasses import dataclass
from random import Random

SEED = 0x0300_0013
LIMIT = 64 * 1024 * 1024


@dataclass
class Case:
    name: str
    data: bytes
    exit: int = 0
    nodes: list | None = None       # Complete preorder when specified.
    required: tuple = ()            # Otherwise check these node fragments.
    diagnostics: list | None = None  # Ordered, one fragment per root cause.
    truncated: bool = False
    closed: tuple = ()
    cut_after: int = 0


# Each literal contributes its exact UTF-8 bytes. Each pair marks a child and
# its role. This lets a reviewer read the grouping and the input together.
def node(kind, *parts, **fields):
    data = bytearray()
    children = 0
    descendants = []
    for part in parts:
        if isinstance(part, str):
            data.extend(part.encode())
        else:
            role, (source, events) = part
            offset = len(data)
            children += 1
            for i, item in enumerate(events):
                descendants.append(dict(item, role=item["role"] if i else role,
                                        start=offset + item["start"], end=offset + item["end"]))
            data.extend(source)
    parent = dict(event="Node", kind=kind, role="root", start=0, end=len(data),
                  children=children, **fields)
    return bytes(data), [parent, *descendants]


def exact(label, *parts, diagnostics=None):
    data, nodes = node("File", *parts)
    return Case(label, data, int(bool(diagnostics)), nodes=nodes, diagnostics=diagnostics)


def name(text):
    return node("Name", text, text=text)


def typ(text):
    return node("Type", text, text=text)


def integer(text):
    return node("Integer", text, text=text)


def binary(left, op, right):
    return node("Binary", ("left", left), f" {op} ", ("right", right), op=op)


def call(target, *args):
    parts = [("target", target), "("]
    for i, value in enumerate(args):
        if i:
            parts.append(",")
        parts.append(("arg", node("Argument", ("value", value), mode="read")))
    return node("Call", *parts, ")")


def function(value):
    stmt = node("Return", "return ", ("value", value), ";")
    body = node("Block", "{ ", ("stmt", stmt), " }")
    return ("decl", node("Function", ("return", typ("int")), " ", ("name", name("Main")),
                        "() ", ("body", body)))


def expression_error(at, found=";"):
    return dict(code="E0005", start=at, end=at + len(found), expected=["expression"],
                found=found, recovery="error_node")


def insertion(at, token, found_at, found):
    return dict(code="E0005", start=found_at, end=found_at + (0 if found == "EOF" else len(found)),
                expected=[token], found=found, recovery="insert_missing_token",
                inserted=dict(start=at, end=at, text=token))


def manual():
    yield exact("protocol/main", function(integer("1")))
    yield exact("protocol/missing-right",
                function(binary(integer("1"), "+", node("ErrorExpr", code="E0005"))),
                diagnostics=[expression_error(24)])
    yield exact("empty")
    yield exact("comment-only", "\ufeff // 中文💡\r\n\t\f// no LF")
    yield exact("bom-crlf", "\ufeff// 中\r\n", function(integer("42")), "\r\n")
    a, b, c = map(name, "abc")
    yield exact("precedence", function(binary(a, "+", binary(b, "*", c))))
    grouped = node("Binary", "(", ("left", a), " + ", ("right", b), ")", op="+")
    yield exact("grouped", function(binary(grouped, "*", c)))
    yield exact("associativity", function(binary(binary(a, "-", b), "-", c)))
    yield exact("coalesce", function(binary(a, "??", binary(b, "??", c))))
    yield exact("generic-or-comparison",
                function(binary(node("Binary", "(", ("left", a), " < ", ("right", b), ")", op="<"),
                                ">", node("Name", "(c)", text="c"))))
    yield exact("rollback", function(binary(binary(a, "<", b), "&&", binary(c, ">", a))))
    yield exact("nested-args", function(call(name("F"), a, call(name("G"), b, c), name("d"))))
    yield exact("generic-call", function(call(node("Name", "F<", ("arg", typ("T")), ">",
                                                   text="F"), name("x"))))
    nested = node("Type", "List<", ("arg", node("Type", "Arm<", ("arg", typ("ExprId")),
                                              ">", text="Arm")), ">", text="List")
    yield exact("nested-generic", function(call(node("Name", "F < ", ("arg", nested),
                                                     " >", text="F"), a)))
    prop = node("Propagate", "(", ("target", call(name("Read"))), "?)")
    yield exact("propagate", function(node("Member", ("target", prop), ".", ("name", name("Size")))))
    member = node("OptionalMember", ("target", name("user")), "?.", ("name", name("Name")))
    yield exact("optional", function(binary(member, "??", name("fallback"))))
    yield exact("min-int", function(node("Unary", "-", ("operand", integer("2147483648")), op="-")))
    yield exact("decimal-spelling", function(integer("00042")))
    chain = a
    for _ in range(63):
        chain = binary(chain, "+", b)
    yield exact("height/64", function(chain))
    yield exact("literals", function(node(
        "List", "[", ("item", node("Byte", r"b'\xFF'", value=255)), ", ",
        ("item", node("Char", "'💡'", value=0x1F4A1)), ", ",
        ("item", node("Char", r"'\u4E2D'", value=0x4E2D)), ", ",
        ("item", node("Boolean", "false", value=False)), ", ", ("item", node("Null", "null")),
        ", ", ("item", node("String", r'"a\"\\\n\r\t\0\u{1F4A1}"', value='a"\\' + "\n\r\t\0💡")),
        ", ", ("item", node("String", '"中\x00\x1a//"', value="中\x00\x1a//")), ", ",
        ("item", node("List", "[]")), ",]")))
    yield exact("interpolation", function(node(
        "Interpolate", '$"', ("part", node("String", "中{{", value="中{")), "{", ("part", a),
        "}{", ("part", node("Interpolate", '$"{', ("part", b), '}"')), "}",
        ("part", node("String", "}} // ", value="} // ")), '"')))
    yield exact("collection", function(node(
        "Index", ("target", node("Slice", ("target", name("items")), "[", ("start", a), "..",
                                 ("end", node("FromEnd", "^", ("value", integer("1")))), "]")),
        "[", ("index", integer("0")), "]")))
    yield exact("optional-type", ("decl", node(
        "Function", ("return", node("OptionalType", ("inner", typ("T")), "?")), " ",
        ("name", name("First")), "<", ("type_param", name("T")), ">(",
        ("param", node("Parameter", ("type", node("Type", "Option<", ("arg", typ("T")), ">",
                                                  text="Option")), " ", ("name", a), mode="read")),
        ") ", ("body", node("Block", "{}")))))


def syntax():
    # Pin observable properties that could be lost even if both parsers
    # lowered the source in the same way.
    examples = [
        ("members", """import std.io;
pub unique mutable type State<T> {
    pub mut ListBuilder<T> Values;
    pub constructor;
    pub mut void Push(T v) { this.Values.Add(v); return; }
}
pub enum Result<T> { Ok(T), Missing, }
void Write(string s) throws io.OutputError;""",
         [dict(kind="Import", text="std.io"), dict(kind="TypeDecl", flags=["pub", "unique", "mutable"]),
          dict(kind="Field", flags=["pub", "mut"]), dict(kind="Constructor", flags=["pub"]),
          dict(kind="Function", flags=["pub", "mut"]), dict(kind="Return", children=0),
          dict(kind="EnumDecl", flags=["pub"]), dict(kind="Variant", children=2),
          dict(kind="Type", role="throws", text="io.OutputError")]),
        ("ownership", """T Take<T,U>(mut Cursor p, move Pair<T,U> pair) {
    let Pair<T,U> { Left: first, Right: _ } = move pair;
    var b = move first;
    b = move second;
    Consume(mut p.Index, move b);
    return move p;
}""", [dict(kind="Parameter", mode="move"), dict(kind="Parameter", mode="mut"),
          dict(kind="Destructure", children=4), dict(kind="Name", role="binding", text="_"),
          dict(kind="Unary", op="move"), dict(kind="Assign", op="="),
          dict(kind="Argument", mode="move"), dict(kind="Argument", mode="mut")]),
        ("flow", """void Loop(List<int> values) {
    foreach (let item in values[..]) {
        while (true) {
            if (let x = item) { continue; } else if (!flag) { break; } else {}
            match (item) { Option<int>.Some(_) => { break; } Option<int>.None => {} }
        }
    }
}""", [dict(kind="Foreach"), dict(kind="While"), dict(kind="Continue"), dict(kind="Break"),
          dict(kind="Name", role="binding", text="x"), dict(kind="If", role="else"),
          dict(kind="MatchStmt"), dict(kind="Pattern", text="Option.Some", children=1),
          dict(kind="Slice", children=1)]),
        ("value-match", """int Read() throws Error {
    return match (TryRead()?(Error.Input)) {
        Ok(v) => { if (v < 0) { throw Error.Bad; } yield v; },
        Err(_) => 0,
    };
}""", [dict(kind="Throw"), dict(kind="MatchExpr"), dict(kind="BlockExpr"), dict(kind="Yield"),
          dict(kind="Name", role="mapping", text="Error.Input")]),
        ("updates", """void Change() {
    var p = shared Node(1, null);
    p.Count += 1;
    p.Count -= 2;
    { let q = p with { Count = 3, Value = 5 }; }
}""", [dict(kind="Assign", op="+="), dict(kind="Assign", op="-="), dict(kind="Shared", children=3),
          dict(kind="Block", role="stmt"), dict(kind="With", children=3), dict(kind="FieldUpdate")]),
        ("interpolation-block", '''string Show() {
    return $"前{ { // } is trivia
        let a = F<List<int>>(xs[1..], xs[..^2], xs[^1]);
        if (a != 0) { yield $"中{a}"; }
        yield "}";
    } }  // 后";
}''', [dict(kind="BlockExpr", role="part"), dict(kind="Interpolate", role="value"),
        dict(kind="String", role="part", value="  // 后"), dict(kind="FromEnd", role="index"),
        dict(kind="FromEnd", role="end"), dict(kind="Slice", children=2)]),
        ("optional-chain", """string Load(int id) throws Error {
    let fallback = Option<string>.None;
    return (LoadUser(id)?)?.Profile?.Name ?? fallback ?? "Anonymous";
}""", [dict(kind="OptionalMember", role="target"), dict(kind="Binary", role="right", op="??"),
          dict(kind="Name", text="Option", children=1)]),
        ("operators", "bool Test() { return !a || b && x + y / 2 % 3 <= z - 1 == (p >= q); }",
         [dict(kind="Binary", role="value", op="||"), dict(kind="Binary", role="right", op="&&"),
          dict(kind="Binary", role="left", op="<="), dict(kind="Binary", role="left", op="/")]),
        ("semantic-only", "int Bad() { return true; } int Main() { return unknownA + unknownB; }",
         [dict(kind="Name", text="unknownB")]),
    ]
    for label, source, required in examples:
        yield Case(label, source.encode(), required=tuple(required))


def recovery():
    yield Case("missing-semicolons", b"""import helper;
int Main() {
    let a = 1
    let b = 2
    return helper.Sum(a, b);
}
""", 1, diagnostics=[insertion(41, ";", 46, "let"), insertion(55, ";", 60, "return")],
               required=(dict(kind="Import", text="helper"), dict(kind="Bind", end=41),
                         dict(kind="Bind", end=55), dict(kind="Return")))
    yield Case("missing-helper", b"pub int Sum(int a, int b) {\n    return a + b\n}\n", 1,
               diagnostics=[insertion(44, ";", 45, "}")], required=(dict(kind="Return", end=44),))
    data = '\ufeffint F() {\r\n    let x = "中文💡" // ;\r\n    return x;\r\n}'.encode()
    at = data.index(b" //")
    yield Case("insertion-before-trivia", data, 1,
               diagnostics=[insertion(at, ";", data.index(b"return"), "return")],
               required=(dict(kind="Bind", end=at), dict(kind="Return")))
    yield exact("missing-divisor",
                function(binary(integer("12"), "/", node("ErrorExpr", code="E0005"))),
                diagnostics=[expression_error(25)])
    tail = b" int After() { return 9; }"
    after = dict(kind="Name", role="name", text="After")
    data = b"int F() { let x = ; let y = x + 2; let z = ; return y; }" + tail
    x, z = data.index(b";"), data.index(b"; return")
    yield Case("independent", data, 1, diagnostics=[expression_error(x), expression_error(z)],
               required=(dict(kind="ErrorExpr", role="value", start=x, end=x),
                         dict(kind="ErrorExpr", role="value", start=z, end=z),
                         dict(kind="Binary", op="+"), after))
    for label, body, token, found in [
        ("missing-rparen", "F(1, 2; return 3;", ")", ";"),
        ("missing-rbracket", "let a = [1, 2; return 3;", "]", ";"),
        ("missing-comma", "let a = [1 2]; return 3;", ",", "2"),
        ("hole-paren", 'return $"x{F(1} y";', ")", "}"),
    ]:
        data = b"int F() { " + body.encode() + b" }" + tail
        pos = data.index(found.encode())
        yield Case(label, data, 1, diagnostics=[insertion(len(data[:pos].rstrip()), token, pos, found)],
                   required=(dict(kind="Return"), after))
    data = b"int F() { return 1;"
    yield Case("missing-at-eof", data, 1, diagnostics=[insertion(len(data), "}", len(data), "EOF")],
               required=(dict(kind="Return"),))
    data = b"int F() { return F(F(1; }"
    yield Case("ambiguous-closure", data, 1, diagnostics=[
        insertion(data.index(b";"), ")", data.index(b";"), ";")])
    data = b"int F() { return - ; }"
    yield Case("missing-unary", data, 1, diagnostics=[expression_error(data.index(b";"))],
               required=(dict(kind="Unary", end=data.index(b";")), dict(kind="ErrorExpr", role="operand")))
    data = b"int F() { return F(a,,c); }" + tail
    yield Case("repeated-comma", data, 1, diagnostics=[expression_error(data.index(b",c"), ",")],
               required=(dict(kind="ErrorExpr"), dict(kind="Name", text="c"), after))
    data = b'import one; import two; ) ;' + tail
    yield Case("broken-declaration", data, 1, diagnostics=[dict(
        code="E0005", start=data.index(b")"), found=")", expected=["declaration"], recovery="synchronize")],
        required=(dict(kind="Import", text="one"), dict(kind="Import", text="two"),
                  dict(kind="ErrorDecl"), after))
    for label, prefix, required in [
        ("half-call", "int F() { return F(1,", [dict(kind="ErrorExpr")]),
        ("broken-statement", 'int F() { ) F(";", G(x,y)); return 1; }', [dict(kind="ErrorStmt"), after]),
        ("stray-delimiters", "}}))]];;", [dict(kind="ErrorDecl"), after]),
        ("bad-import", "import broken. ; import good;", [dict(kind="ErrorDecl", role="import", start=0, end=16), dict(kind="Import", text="good"), after]),
        ("parameter", "int F(int a,, int b) { return b; }", [dict(kind="ErrorType",role="param",start=12,end=12),after]),
        ("invalid-type", "type Broken { List<1> Items; }", [dict(kind="ErrorType"), after]),
    ]:
        yield Case(label, prefix.encode() + (b"" if label == "half-call" else tail), 1,
                   required=tuple(required))
    for count in (100, 101):
        prefix = b"int F() {\n"
        line = b"let x = ;\n"
        offsets = [len(prefix) + i * len(line) + line.index(b";") for i in range(100)]
        yield Case(f"diagnostic-cap/{count}", prefix + line * count + b"}" + tail, 1,
                   diagnostics=[expression_error(i) for i in offsets], truncated=count > 100,
                   required=(after,) if count == 100 else ())


def fatal():
    yield Case("utf8/valid-suffix", b"int a \xff longer text", 1, nodes=[], diagnostics=[
        dict(code="E0000", start=6, end=7, recovery="stop")])
    for suffix, end in [(b"\xff", 1), (b"\xf0\x9f\x92", 3), (b"\xc0\x80", 1)]:
        prefix = b"int F() {} // "
        at = len(prefix)
        yield Case("utf8/" + suffix.hex(), prefix + suffix, 1, nodes=[], diagnostics=[
            dict(code="E0000", start=at, end=at + end, recovery="stop")])
    prefix = "import ok; int Before() {} "
    head = prefix + "int Bad() { return "
    for label, expr, code, marker in [
        ("unknown", "💡; }", "E0001", "💡"),
        ("escape", r'"中\q"; }', "E0004", r"\q"),
        ("string-eof", '"open', "E0002", '"'),
        ("unpaired", '$"x}"; }', "E0003", "}"),
        ("empty-char", "''; }", "E0009", "''"),
        ("wide-byte", "b'中'; }", "E0010", "中"),
    ]:
        data = (head + expr).encode()
        at = data.index(marker.encode(), len(head))
        yield Case(label, data, 1, diagnostics=[dict(code=code, recovery="stop", start=at,
                                                     end=at + len(marker.encode()))],
                   required=(dict(kind="File", children=2), dict(kind="Name", text="Before")))
    for label, expr in [
        ("left", "+".join(["a"] * 65)),
        ("right", "??".join(["a"] * 128)),
        ("parens", "(" * 80 + "a" + ")" * 80),
        ("strings", '$"{' * 70 + "1" + '}"' * 70),
        ("trial", " < ".join(["a"] * 2048)),
        ("types", "List<" * 80 + "int" + ">" * 80 + " F() {}"),
    ]:
        data = prefix + expr if label == "types" else head + expr + "; }"
        yield Case("deep/" + label, data.encode(), 1, diagnostics=[dict(code="E0006", recovery="stop")],
                   required=(dict(kind="File", children=2), dict(kind="Name", text="Before")))


def generated():
    rng = Random(SEED)

    def expr(depth):
        if not depth:
            return rng.choice([name("x"), name("y"), integer(str(rng.randrange(100)))])
        left, right = expr(depth - 1), expr(depth - 1)
        op = rng.choice(["+", "*", "<", "==", "||", "??", "-", "%"])
        if rng.randrange(3) == 0:
            return call(name("F"), left, right)
        return node("Binary", "(", ("left", left), f" {op} ", ("right", right), ")", op=op)

    for i in range(12):
        value = expr(rng.randrange(2, 5))
        yield exact(f"seed/{i}", function(value))
        pos = len(b"int Main() { return ") + len(value[0]) + 3
        yield exact(f"seed/{i}/hole", function(binary(value, "/", node("ErrorExpr", code="E0005"))),
                    diagnostics=[expression_error(pos)])


def streams():
    yield Case("closed/flush", b"", 2, closed=("stdout",))
    yield Case("closed/diagnostic", b"\xff", 2, closed=("stdout",))
    yield Case("closed/both", b"int Main() { return 1 + ; }", 2, closed=("stdout", "stderr"))
    yield exact("pipe/large", function(node("String", '"' + "x" * 65536 + '"', value="x" * 65536)))
    many = b"int F() { return 1; }\n" * 2048
    yield Case("closed/write", many, 2, closed=("stdout",))
    yield Case("closed/after-prefix", many, 2, cut_after=1024)
    yield Case("limit/exact", b" " * LIMIT, nodes=[
        dict(event="Node", kind="File", role="root", start=0, end=LIMIT, children=0)])
    yield Case("limit/over", b" " * (LIMIT + 1), 2)
    yield Case("limit/before-utf8", b"\xff" + b" " * LIMIT, 2, closed=("stderr",))
