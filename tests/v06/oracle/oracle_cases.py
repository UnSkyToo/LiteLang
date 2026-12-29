"""Handwritten, executable expectations. No build output is an input here."""
from dataclasses import dataclass, field, replace
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[2]


@dataclass(frozen=True)
class Run:
    code: int = 42
    out: str = ""
    args: tuple = ()
    stdin: bytes = b""
    err: str = ""
    closed: bool = False
    files: dict = field(default_factory=dict)
    path: str = ""  # causal obligation, NOT an inferred runtime event
    lists: tuple | None = None  # list copies, retains, releases
    copy_bytes: int | None = None
    gc: tuple = ()
    min_alloc: int = 0


@dataclass(frozen=True)
class Reject:
    code: str
    primary: tuple
    related: tuple = ()
    file: str = "main.lite"


@dataclass(frozen=True)
class Case:
    group: str
    name: str
    sources: dict
    runs: tuple = ()
    reject: Reject | None = None
    target: str = ""
    instances: tuple = ()


def fixture(name):
    return (HERE / (name + ".lite")).read_bytes()


def hand(name):
    return (ROOT / "tests/checker/hand" / name / "main.lite").read_bytes()


def example(name):
    return (ROOT / "examples" / (name + ".lite")).read_bytes()


def change(data, old, new):
    if data.count(old.encode()) != 1:
        raise ValueError("expected one source anchor: " + old)
    return data.replace(old.encode(), new.encode())


def ok(group, name, data, *runs, instances=()):
    return Case(group, name, {"main.lite": data}, runs, instances=instances)


def bad(group, name, data, code, primary, *related):
    return Case(group, name, {"main.lite": data}, reject=Reject(code, primary, related))


def core():
    add = example("add")
    yield ok("add", "add", add, Run(path="Main -> Add(40, 2) -> 42"), instances=("Add",))
    yield ok("add", "add41", change(add, "40", "41"), Run(43), instances=("Add",))
    yield bad("add", "add-type", change(add, "40", "true"), "E0104", (64, 68), (8, 11))
    yield bad("add", "unreachable", b"int Hidden() { return false; }\n" + add, "E0104", (22, 27))

    boundary = fixture("boundary")
    skip = Run(0, "ok 0\n", lists=(0, 0, 2),
               path="skip Visit, Step, Add and index; From consumes b, Compute releases values")
    fail = Run(13, "visit 1\nbad\n", ("x",), lists=(0, 0, 2),
               path="Visit -> reserve b -> Step.Err -> cancel -> Compute drops b; no Add, From or success read")
    success = "Visit -> reserve b -> Step.Ok -> activate -> Add -> From(move b) -> index -> drop values"
    good = Run(42, "visit 2\nok 42\n", ("x", "x"), lists=(0, 0, 2), path=success)
    yield ok("boundary", "boundary", boundary, skip, fail, good)
    yield ok("boundary", "inclusive", change(boundary, "n > 0", "n >= 0"),
             Run(42, "visit 0\nok 42\n", lists=(0, 0, 2), path=success), fail, good)
    # Instrument the source too. A final result cannot distinguish a skipped Step from a discarded result.
    traced = change(boundary, "if (n == 1)", 'print("step");\n    if (n == 1)')
    traced = change(traced, "b.Add(Step(n)?);", 'b.Add(Step(n)?);\n        print("added");')
    yield ok("boundary", "step-trace", traced, skip, replace(fail, out="visit 1\nstep\nbad\n"),
             replace(good, out="visit 2\nstep\nadded\nok 42\n"))
    moved = change(boundary, "return values[0];", "return b.Count;")
    yield bad("boundary", "boundary-moved", moved, "E0205", (390, 391), (334, 335))
    yield bad("boundary", "boundary-spaced", change(moved, "return b.Count;", "return //猫\n   b.Count;"),
              "E0205", (399, 400), (334, 335))


def flow():
    find = fixture("find")
    yield ok("flow", "find", find, Run(49, "data\ntest 4\ndata\n",
             path="Data once per Find; continue 0; yield 4 exits foreach; break -1 then yield 9; never test 7"))
    yield ok("flow", "swapped", change(find, "x >= limit && Accept(x)", "Accept(x) && x >= limit"),
             Run(49, "data\ntest 1\ntest 4\ndata\ntest 1\ntest 4\n"))
    yield ok("flow", "loops", fixture("loops"), Run(42,
             "test 0\ntest 0\n2:2\ntest 1\ntest 0\ntest 1\n2:2\ntest 2\n-1:2\n",
             path="empty slice, singleton, then outer continue, inner continue/break, outer break"))
    yield ok("flow", "presence", fixture("presence"), Run(42,
             "absent\n-1\npresent\nfallback\n7\npresent\n0\n",
             path="None skips both arms; Some(None) alone needs fallback; Some(Some(0)) keeps zero"))
    optional = fixture("optional")
    yield ok("flow", "optional", optional, Run(0,
             "load\nerror\nload\ndefault\n9\nload\narg\nget\ndefault\n9\nload\narg\nget\n42\n",
             path="error skips Arg/Get/Default; absent skips Arg/Get; final value skips Default"))
    eager = change(optional, "return (Load(mode)?)?.Get(Arg()) ?? Default();",
                   "let fallback = Default();\n    return (Load(mode)?)?.Get(Arg()) ?? fallback;")
    yield ok("flow", "eager", eager, Run(0,
             "default\nload\nerror\ndefault\nload\n9\ndefault\nload\narg\nget\n9\ndefault\nload\narg\nget\n42\n"))
    yield bad("flow", "lambda-yield", hand("fn_yield"), "E0704", (77, 85))
    yield bad("flow", "lambda-break", hand("fn_break"), "E1303", (83, 89))
    ordered = fixture("ordered")
    yield ok("flow", "ordered", ordered, Run(42, "a=4\nc=3\nb=20\n1\n2\n3\n",
             path="update preserves position; deletion and reinsertion append; duplicates do not append"))
    yield bad("flow", "order-moved", change(ordered, "return old", "return edits.Count"),
              "E0205", (509, 514), (207, 212))


def diagnostics():
    copy = change(fixture("list"), "let xs = List<int>.From(move b);\n    return Sum(xs);",
                  "let xs = b;\n    return 42;")
    moved = change(fixture("conditional"), "return 21;", "return b.Count + 20;")
    cases = [
        ("copy", copy, "E0203", (146, 147), (79, 80)),
        ("receiver", moved, "E0205", (171, 172), (154, 155)),
        ("allocation", fixture("nested"), "E0501", (135, 150), (123, 168)),
        ("missing-yield", fixture("yield"), "E0704", (72, 73), (34, 73)),
    ]
    prefix = "// 界😀\r\n".encode()
    for name, data, code, primary, related in cases:
        yield bad("diag", name, data, code, primary, related)

        def shifted(span):
            return tuple(len(prefix) + p + data[:p].count(b"\n") for p in span)

        yield bad("diag", name + "-crlf", prefix + data.replace(b"\n", b"\r\n"),
                  code, shifted(primary), shifted(related))


def resources():
    items = fixture("list")
    yield ok("resources", "list", items, Run(lists=(0, 0, 1), path="From consumes b, Sum borrows xs"))
    bind = change(items, "return Sum(xs);", "let ys = xs;\n    return Sum(ys);")
    yield ok("resources", "bind", bind, Run(lists=(0, 1, 2), path="retain xs, release ys then xs"))
    overwrite = change(change(items, "let xs", "var xs"), "return Sum(xs);", "xs = xs;\n    return Sum(xs);")
    yield ok("resources", "self-assign", overwrite, Run(lists=(0, 1, 2), path="retain RHS before release"))
    snapshot = change(items, "List<int>.From(move b);", "b.ToList();\n    b.Clear();")
    yield ok("resources", "snapshot", snapshot, Run(lists=(2, 0, 2), path="copy two elements, Clear keeps storage"))
    text = fixture("text")
    yield ok("resources", "text", text, Run(copy_bytes=4))
    yield ok("resources", "text-handle", change(text, "return 38 + Length(s);",
             "let t = s;\n    return 38 + Length(t);"), Run(copy_bytes=4, path="second handle shares text"))
    yield ok("resources", "conditional", fixture("conditional"),
             Run(lists=(0, 0, 2), path="true: Take drops b; false: Run drops b"))
    yield ok("resources", "overwrite", fixture("overwrite"), Run(42, "ok\nmapped\nok\nok!\nnew ok!\n",
             path="failure maps Read and drops old once; success gets new value before dropping old"))
    for index, (out, path) in enumerate([
        ("step\ntake\n42\n", "Step.Ok -> Take consumes b and drops it before returning"),
        ("step\nargument\n", "Step.Err -> Run drops pending b; Take never entered"),
        ("step\ntake\ncallee\n", "Step.Ok -> Take consumes b and drops it on throw; Run must not release again"),
    ]):
        yield ok("resources", f"cleanup-{index}", hand("cleanup_" + str(index)),
                 Run(0, out, path=path, lists=(0, 0, 2)))
    yield ok("resources", "partial", hand("cleanup_partial"), Run(42, "1\n2\ncaught\n",
             path="release element 1 and partial list in Collect; never evaluate Make(3)"))
    yield ok("resources", "jump", hand("cleanup_jump"), Run(42, "20\n42\n", lists=(0, 0, 3),
             path="drop b on continue and break, then drop temporary list"))
    yield bad("resources", "cleanup-moved", hand("cleanup_moved"), "E0205", (214, 215), (157, 158))


def abi():
    yield ok("layout", "layout", fixture("layout"), Run())
    yield ok("layout", "stride", fixture("stride"), Run(42, "65:20\nskip\n66:31\n67:22\nend\n"))
    yield bad("layout", "tag-type", change(fixture("layout"), "Value.Wide(0)", "Value.Wide(false)"),
              "E0104", (413, 418))
    slots = fixture("slots")
    yield ok("layout", "slots", slots, Run(lists=(0, 0, 1), path="environment k=2; Read writes acc and success"))
    yield ok("layout", "slots-err", change(slots, "move xs, n))", "move xs, -1))"),
             Run(8, lists=(0, 0, 1), path="Read drops xs on throw; no Add or success read"))
    late = change(slots, "if (n < 0) { throw Fault.Bad; }\n    acc.Total += xs[0];",
                  "acc.Total += xs[0];\n    if (n < 0) { throw Fault.Bad; }")
    late = change(change(late, "move xs, n))", "move xs, -1))"), "Err(_) => 8", "Err(_) => acc.Total + 8")
    yield ok("layout", "slots-written", late, Run(28, lists=(0, 0, 1),
             path="acc.Total becomes 20 before Err; failure retains mutation and drops xs"))
    yield ok("layout", "first", fixture("first"), Run(lists=(0, 1, 3)),
             instances=("First<int>", "First<string>", "First<List<int>>"))
    batch = example("batch")
    yield ok("batch", "batch", batch, Run(path="include borrows limit; Total.Report(20), Total.Report(22)"))
    yield ok("batch", "strict", change(batch, "x >= limit", "x > limit"), Run(22))
    yield ok("batch", "method", hand("method_instances"), Run(),
             instances=("Store<int>.Read<Low>", "Store<int>.Read<High>"))
    yield ok("batch", "address", hand("fn_value"), Run(), instances=("Identity<int>", "Inc"))
    yield ok("batch", "mut", hand("fn_each"), Run(path="three visits share one mutable environment"))
    yield ok("batch", "callback-fail", hand("fn_failure"), Run(42, "invoke\nfail\ncaught\n",
             path="mut capture changes survive Fail; handler sees 40"))
    yield bad("batch", "growth", hand("instance_growth"), "E1003", (26, 35))
    yield bad("batch", "escape", hand("fn_escape"), "E1703", (36, 50), (37, 38))
    yield bad("batch", "signature", hand("fn_wrong_result"), "E0104", (42, 46))


def gc():
    yield ok("gc", "null", fixture("null"), Run(lists=(0, 0, 0), path="pure null, no tracing library"))
    yield ok("gc", "cycle", example("cycle"), Run(0, gc=(2, 0), min_alloc=2,
             path="both reachable before root pop; cycle reclaimed afterwards"))
    yield ok("gc", "nested", fixture("nested"), Run(gc=(3, 0), min_alloc=3,
             path="protect first Leaf before second, both before Pair; Pair keeps both reachable"))
    yield ok("gc", "heap", fixture("heap"), Run(gc=(2, 0), lists=(0, 0, 2), min_alloc=8,
             path="Next traced; sweeping two nodes releases two labels and two lists"))
    yield ok("gc", "roots", fixture("roots"), Run(42, "20\n22\n", gc=(0,), min_alloc=6,
             path="keep field owner live across allocation; no root left after continue or back edge"))
    yield bad("gc", "forbid-cycle", example("cycle"), "E0501", (94, 114), (202, 213))
    yield bad("gc", "forbid-heap", fixture("heap"), "E0501", (116, 150), (274, 280))
    yield bad("gc", "forbid-dead", b"mutable type Cell { int Value; }\nint Main() {\n"
              b"    if (false) { let item = shared Cell(42); }\n    return 42;\n}\n",
              "E0501", (74, 89))


def project(name, entry, runs, *, target="probe", reject=None):
    files = {
        "src/syntax/scanner/scan.lite": (ROOT / "selfhost/src/syntax/scanner/scan.lite").read_bytes(),
        f"src/cmd/{target}/main.lite": entry,
        "lite.toml": (f'[project]\nname = "scan"\nsource = "src"\n\n[targets]\n'
                      f'{target} = "cmd.{target}"\n').encode(),
    }
    return Case("scanner", name, files, runs, reject, target)


def lexer():
    raw = fixture("scanner")
    observed = Run(42, "found:1:5\nend:2:2\nE0001:2\nfound:0:1\ntext:6:8\n"
                   "found:0:1\ntext:2:5\nfound:0:1\nE0004:2:4:4\n",
                   path="Next writes cursor on both exits; NextStringPart raw, decoded and invalid escape")
    yield project("cursor", raw, (observed,))
    yield project("rename", change(raw, "abc7", "w"), (replace(observed, out=observed.out.replace(
                  "found:1:5", "found:1:2")),), target="inspect")
    bad_entry = change(raw, "return 42;", "return false;")
    offset = bad_entry.index(b"return false;") + 7
    yield project("cursor-type", bad_entry, (),
                  reject=Reject("E0104", (offset, offset + 5), file="src/cmd/probe/main.lite"))
    # Preserve the actual manifest and sources, with no prebuilt files or answers.
    base = ROOT / "selfhost"
    files = {"lite.toml": (base / "lite.toml").read_bytes()}
    files.update({p.relative_to(base).as_posix(): p.read_bytes()
                  for p in sorted((base / "src").rglob("*.lite"))})
    runs = (
        Run(0, '{"kind":"Eof","start":0,"end":0}\n', stdin=b""),
        Run(0, '{"kind":"StringStart","start":0,"end":1}\n'
               '{"kind":"Text","start":1,"end":4,"value":"猫"}\n'
               '{"kind":"StringEnd","start":4,"end":5}\n'
               '{"kind":"Eof","start":5,"end":5}\n', stdin='"猫"'.encode(),
            path="raw value; at end skip ByteAt"),
        Run(0, '{"kind":"InterpolatedStart","start":0,"end":2}\n'
               '{"kind":"Text","start":2,"end":4,"value":"\\u000a"}\n'
               '{"kind":"HoleStart","start":4,"end":5}\n'
               '{"kind":"StringStart","start":5,"end":6}\n'
               '{"kind":"Text","start":6,"end":7,"value":"x"}\n'
               '{"kind":"StringEnd","start":7,"end":8}\n'
               '{"kind":"HoleEnd","start":8,"end":9}\n'
               '{"kind":"StringEnd","start":9,"end":10}\n'
               '{"kind":"Eof","start":10,"end":10}\n', stdin=b'$"\\n{"x"}"'),
        Run(0, '{"kind":"ByteLiteral","start":0,"end":4,"value":65}\n'
               '{"kind":"CharLiteral","start":5,"end":11,"value":128512}\n'
               '{"kind":"Eof","start":11,"end":11}\n', stdin="b'A' '😀'".encode()),
        Run(1, '{"kind":"StringStart","start":0,"end":1}\n'
               '{"kind":"Error","code":"E0004","start":2,"end":4}\n', stdin=b'"a\\q"'),
        Run(1, '{"kind":"Error","code":"E0000","start":1,"end":2}\n', stdin=b'a\xff'),
        # Windows anonymous pipe with the reader closed before spawn: ERROR_NO_DATA.
        Run(2, err="stdout 232\n", closed=True, stdin=b'"' + b"\\n" * 16384 + b'"',
            path="closed pipe during escaped output; drop string.From temporary, propagate Output"),
    )
    yield Case("lexer", "lexer", files, runs, target="lexer")
    source = "src/cmd/lexer/main.lite"
    broken = files.copy()
    broken[source] += b"\nint Uncalled() { return false; }\n"
    offset = broken[source].rindex(b"false")
    yield Case("lexer", "lexer-invalid", broken,
               reject=Reject("E0104", (offset, offset + 5), file=source), target="lexer")


def driver():
    source = fixture("driver")
    yield ok("driver", "binary", source, Run(42, "5 3 65280 65280\nshort\nconflict 0\naborted\n",
             files={"证据.bin": b"!\x00\xff\x00\x00"}, path="commit bytes, reject CreateNew, abort replacement"))
    changed = change(source, "binary.AppendI32LE(mut data, 65280);", "binary.AppendI32LE(mut data, -1);")
    yield ok("driver", "signed", changed, Run(42, "5 3 -1 65535\nshort\nconflict 0\naborted\n",
             files={"证据.bin": b"!\xff\xff\xff\xff"}))
    reused = change(source, 'print("aborted");', 'writer.WriteUtf8("again")?(Problem.Write);')
    start = reused.index(b"writer.WriteUtf8(\"again")
    moved = reused.index(b"move writer") + len(b"move ")
    yield bad("driver", "writer-reuse", reused, "E0205", (start, start + 6), (moved, moved + 6))
    yield ok("driver", "process", fixture("process"), Run(42, echo_output(),
             path="self echo empty/space/quote/Unicode/backslash; nonzero exit; ready before timeout"))


def echo_output(stderr=b"err\n"):
    stdout = '\na b\n"\n中文\n\\\n'.encode()
    lines = ["exit 19", f"bytes {len(stdout)} {len(stderr)}"]
    for tag, data in (("out", stdout), ("err", stderr), ("ready", b"ready\n")):
        lines.extend(f"{tag} {n}" for n in data)
    return "\n".join(lines) + "\ntimeout\n"


def corpus():
    for group in (core, flow, diagnostics, resources, abi, gc, lexer, driver):
        yield from group()
