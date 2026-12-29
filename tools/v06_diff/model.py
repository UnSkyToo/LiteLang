"""Frozen v1 finite domain from docs/experiments/verification-v0.5.0.md."""

import operator
import random
from dataclasses import asdict, dataclass, replace
from pathlib import Path

FIXTURES = Path(__file__).resolve().parents[2] / "tests/v06/diff"
GENERATOR = "bounded-int-list-v1"
PLAIN = (60000, 60001, 60002, 60005, 60006, 60010)
HAND = ("boundary", "option", "snapshot", "roots", "files")
PROFILES = ("Fast", "O2", "Oz")
OPS = {"+": operator.add, "-": operator.sub, "*": operator.mul}
REWRITE = ("Both predicates run at most once per element, in order. Visit runs only "
           "after the comparison passes. No binding, loan or temporary crosses either if.")


@dataclass(frozen=True)
class Parameters:
    values: tuple[int, ...]
    comparison: str
    op: str
    scale: int
    extra: int
    bad: int


def parameters(seed):
    rng = random.Random(seed)
    items = list(range(5)) + [rng.randint(0, 8) for _ in range(rng.randint(0, 9))]
    rng.shuffle(items)
    return Parameters(tuple(items), rng.choice(["<", "<="]), rng.choice(["+", "-", "*"]),
                      rng.randint(1, 11), rng.randint(0, 6), rng.choice([1, 2]))


def render(p, nested):
    guard = f"x {p.comparison} n"
    add = "b.Add(Step(x, n)?);"
    line = (f"if ({guard}) {{ if (Visit(x)) {{ {add} }} }}" if nested else
            f"if ({guard} && Visit(x)) {{ {add} }}")
    return f'''enum Fault {{ Bad }}

bool Visit(int x) {{
    print($"visit {{x}}");
    return x != 0;
}}

int Step(int x, int n) throws Fault {{
    if (n == 3 && x == {p.bad}) {{ throw Fault.Bad; }}
    return (x {p.op} {p.scale}) + {p.extra};
}}

int Compute(int n) throws Fault {{
    var b = ListBuilder<int>();
    foreach (let x in {list(p.values)}) {{
        {line}
    }}
    let values = List<int>.From(move b);
    var total = 0;
    foreach (let value in values) {{ total += value; }}
    return total;
}}

int Main(List<string> args) {{
    return match (Compute(args.Count)) {{
        Ok(value) => {{ print($"sum {{value}}"); yield 42; }},
        Err(_) => {{ print("error"); yield 13; }}
    }};
}}
'''


def answer(exit_code, lines, *, roots=(), files=None, snapshot=False):
    return dict(exit=exit_code, stdout="".join(line + "\n" for line in lines),
                files=files or {}, gc=list(roots), snapshot=snapshot)


def evaluate(p, n):
    """No source or IR inspection. At most 14 visits, abs(total) <= 14*(8*11+6)."""
    gate = {"<": operator.lt, "<=": operator.le}[p.comparison]
    trace, total = [], 0
    for x in p.values:
        if gate(x, n):
            trace.append(f"visit {x}")
            if x:
                if n == 3 and x == p.bad:
                    return answer(13, trace + ["error"])
                total += OPS[p.op](x, p.scale) + p.extra
    return answer(42, trace + [f"sum {total}"])


EXPECTED = {
    "boundary": [answer(0, ["ok 0"]), answer(13, ["visit 1", "bad"]),
                 answer(42, ["visit 2", "ok 42"])],
    "option": [answer(0, ["load", "error", "load", "default", "9", "load", "arg", "get",
                          "default", "9", "load", "arg", "get", "42"])],
    "snapshot": [answer(42, ["99"], snapshot=True)],
    "roots": [answer(42, [], roots=(3, 0))],
    "files": [answer(42, ["written", "preserved"], files={"out.txt": "雪\n"})],
}


@dataclass(frozen=True)
class Case:
    kind: str
    seed: int | None = None
    nested: bool = False
    # Only shrinking can override the list or reduce the domain or body.
    values: tuple[int, ...] = ()
    stage: int = 0
    inputs: tuple[int, ...] = ()

    @property
    def name(self):
        if self.kind == "random":
            return f"{self.seed}-" + ("nested" if self.nested else "short")
        return self.kind

    @property
    def p(self):
        original = parameters(self.seed)
        return replace(original, values=self.values) if self.values else original

    @property
    def domain(self):
        if self.kind in HAND:
            return range(len(EXPECTED[self.kind]))
        return self.inputs or range(4)

    @property
    def plain(self):
        return self.kind in HAND or (self.seed in PLAIN and not self.nested)

    def source(self):
        if self.kind in HAND:
            return (FIXTURES / (self.kind + ".lite")).read_bytes()
        if self.stage == 0:
            return render(self.p, self.nested).encode()
        # The reducer only specializes zero-only lists at n=0. Visit returns
        # false there, so neither Step nor Add nor the error arm can be reached.
        if self.stage == 1:
            condition = f'''    foreach (let x in {list(self.p.values)}) {{
        if (x < args.Count) {{ print($"visit {{x}}"); }}
    }}'''
        else:
            condition = '    if (0 < args.Count) { print("visit 0"); }'
        return ('int Main(List<string> args) {\n' + condition +
                '\n    print("sum 0");\n    return 42;\n}\n').encode()

    def expected(self, n):
        return EXPECTED[self.kind][n] if self.kind in HAND else evaluate(self.p, n)

    def plan(self):
        return dict(generator=GENERATOR, case=asdict(self),
                    parameters=None if self.kind in HAND else asdict(self.p),
                    rewrite=REWRITE if self.kind == "random" else None,
                    inputs=[dict(argv=["x"] * n, expected=self.expected(n)) for n in self.domain])

    @classmethod
    def restore(cls, data):
        """Accept only finite generator states, never saved shell arguments or executables."""
        case = cls(**{**data, "values": tuple(data["values"]), "inputs": tuple(data["inputs"])})
        if case.kind not in HAND + ("random", "slt-sle"):
            raise ValueError("unknown family")
        if case.kind in HAND:
            if case != cls(case.kind):
                raise ValueError("changed hand case")
            return case
        if type(case.seed) is not int or not 0 <= case.seed <= 0xffffffff or type(case.nested) is not bool:
            raise ValueError("invalid seed or variant")
        if case.kind == "slt-sle" and (case.seed != 60000 or case.nested):
            raise ValueError("wrong injected case")
        it = iter(parameters(case.seed).values)
        if any(type(x) is not int or x not in it for x in case.values):
            raise ValueError("not a subsequence")
        if any(type(n) is not int or n not in range(4) for n in case.inputs):
            raise ValueError("invalid input")
        if type(case.stage) is not int or case.stage not in (0, 1, 2):
            raise ValueError("invalid stage")
        if case.stage and (case.kind != "slt-sle" or case.inputs != (0,) or case.values != (0,)):
            raise ValueError("invalid specialization")
        return case
