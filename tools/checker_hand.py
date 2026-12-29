"""Check independent LiteLang v0.5 hand cases. See tests/checker/hand/README.md."""

import argparse
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile


ROOT = Path(__file__).resolve().parents[1]
HAND = ROOT / "tests/checker/hand"
WORK = ROOT / "target/v06/events/checker-hand"
FAMILIES = {
    "Declaration", "Body", "Expression", "Conversion", "Binding", "Call",
    "Capture", "Access", "Cleanup", "Instance", "CallEdge", "Effects",
    "Diagnostic", "Summary",
}


class Difference(ValueError):
    pass


def require(condition, message):
    if not condition:
        raise Difference(message)


def unique(pairs):
    result = {}
    for key, value in pairs:
        require(key not in result, f"duplicate JSON key {key}")
        result[key] = value
    return result


def parse(raw):
    return json.loads(raw.decode("utf-8"), object_pairs_hook=unique, parse_constant=reject)


def reject(value):
    raise Difference(f"invalid JSON constant {value}")


def lines(raw):
    require(raw.endswith(b"\n") and b"\r" not in raw, "expected LF-terminated JSONL")
    objects = [parse(line) for line in raw[:-1].split(b"\n")]
    require(all(isinstance(item, dict) for item in objects), "expected objects")
    return objects


def validate_spans(item, sources):
    if isinstance(item, list):
        for part in item:
            validate_spans(part, sources)
    if not isinstance(item, dict):
        return
    if "file" in item and ("start" in item or "end" in item):
        name = item["file"]
        a, b = item["start"], item["end"]
        require(type(a) is int and type(b) is int and 0 <= a <= b, f"bad interval {item}")
        if name in sources:
            src = sources[name]
            require(b <= len(src), f"out of range {item}")
            for i in (a, b):
                require(i == len(src) or src[i] & 0xc0 != 0x80, f"split UTF-8 {item}")
        else:
            require(name.startswith("std."), f"unknown source {name}")
    for key, part in item.items():
        require(key not in {"type_id", "body_id", "instance_id", "symbol_id", "expr_id"},
                f"unstable identity {key}")
        validate_spans(part, sources)


def matches(want, got):
    if type(want) is not type(got):
        return False
    if isinstance(want, list):
        return len(want) == len(got) and all(matches(a, b) for a, b in zip(want, got))
    if not isinstance(want, dict):
        return want == got
    if "$execution" in want:
        require(want["$execution"] is True and want.get("event") == "CallEdge",
                "execution filter requires a CallEdge")
        if got.get("kind") == "address":
            return False
        want = {k: v for k, v in want.items() if k != "$execution"}
    if want.get("$within"):
        if not ("start" in got and "end" in got
                and want["start"] <= got["start"] <= got["end"] <= want["end"]):
            return False
        want = {k: v for k, v in want.items() if k not in {"start", "end", "$within"}}
    for key, expected in want.items():
        if key not in got:
            return False
        if key == "related":
            if not all(any(matches(site, actual) for actual in got[key]) for site in expected):
                return False
        elif not matches(expected, got[key]):
            return False
    return True


def find_one(expected, rows):
    hits = [i for i, row in enumerate(rows) if matches(expected, row)]
    if len(hits) != 1:
        near = [row for row in rows if row.get("event") == expected["event"]]
        near.sort(key=lambda row: abs(row.get("start", 0) - expected.get("start", 0)))
        raise Difference(f"expected once {expected}, found {len(hits)}, nearest {near[:2]}")
    return hits[0]


def check_events(case, rows):
    validate_spans(rows, case.sources)
    expect = case.expected
    require([i for i, r in enumerate(rows) if r["event"] == "Summary"] == [len(rows) - 1],
            "Summary must be unique and last")
    summary = rows[-1]
    diagnostics = [r for r in rows if r["event"] == "Diagnostic"]
    require(type(summary["errors"]) is int and summary["errors"] == len(diagnostics),
            "diagnostic count mismatch")
    blocked = sum(row["event"] == "Binding" and row.get("status") == "blocked" for row in rows)
    require(type(summary["blocked"]) is int and summary["blocked"] == blocked,
            f"expected {blocked} unresolved bindings, got {summary['blocked']}")
    require(bool(diagnostics) == case.bad, "incorrect success or failure")
    for row in diagnostics:
        require(re.fullmatch(r"E[0-9]{4}", row["code"]) and row["code"] != "E9001",
                f"invalid source error {row}")
        require("file" in row and "start" in row and "end" in row, f"missing location {row}")
        if not case.syntax:
            require(not row["code"].startswith("E00"), f"unexpected syntax error {row}")
    selected = []
    ordered = []
    for row in expect:
        index = find_one(row, rows)
        require(index not in selected, f"one event satisfied multiple assertions {row}")
        selected.append(index)
        if row["event"] in case.info.get("ordered", []):
            ordered.append(index)
    require(ordered == sorted(ordered), f"out of order {ordered}")
    for forbidden in case.info.get("absent", []):
        require(not any(matches(forbidden, r) for r in rows), f"forbidden fact {forbidden}")


class Case:
    def __init__(self, info):
        self.info = info
        self.name = info["id"]
        require(re.fullmatch("[a-z0-9_]+", self.name), "invalid case name")
        directory = HAND / self.name
        self.sources = {p.name: p.read_bytes() for p in sorted(directory.glob("*.lite"))}
        self.src = self.sources["main.lite"]
        for src in self.sources.values():
            require(src.endswith(b"\n") and b"\r" not in src
                    and not src.decode().startswith("\ufeff"), "expected UTF-8 LF source")
        self.expected = lines((directory / "expected.jsonl").read_bytes())
        self.bad = "run" not in info
        self.diagnostics = [row for row in self.expected if row["event"] == "Diagnostic"]
        self.syntax = (info.get("cause") == "generic_interface_method"
                       or any(row.get("code") == "E0005" for row in self.diagnostics))
        self.flags = [] if info.get("gc") else ["--no-gc"]
        validate_spans(self.expected, self.sources)
        validate_spans(info, self.sources)
        require(len(self.expected) > 1, "missing hand assertions")
        require(bool(self.diagnostics) == self.bad, "expected a diagnostic for a negative")
        status = "error" if self.bad else "ok"
        require(matches(dict(event="Summary", version=1, phase="check", status=status,
                             truncated=False), self.expected[-1]), "bad hand summary")
        for row in self.diagnostics:
            require("code" in row or info.get("cause"), f"missing failure cause {row}")
            require(row.get("$within", True) is True, "bad diagnostic interval marker")
            if "code" in row:
                require(re.fullmatch(r"E[0-9]{4}", row["code"]), f"bad code {row}")
        for row in self.expected:
            require(row["event"] in FAMILIES, f"unknown expected event {row}")
            find_one(row, self.expected)
            if "declaration" in row:
                site = row["declaration"]
                name = self.sources[site["file"]][site["start"]:site["end"]].decode()
                require(name.isidentifier(), f"bad declaration name {name!r} in {row}")
        for absent in info.get("absent", []):
            require(not any(matches(absent, row) for row in self.expected),
                    f"contradictory expectation {absent}")
        if not self.bad:
            require(info["run"]["live"] == 0, "missing live=0 assertion")
            for pattern in info["run"].get("ir", []):
                re.compile(pattern)

    def stage(self, path, reverse=False):
        path.mkdir(parents=True)
        for name in sorted(self.sources, reverse=reverse):
            (path / name).write_bytes(self.sources[name])


def run(path, label, command, code):
    args = list(map(str, command))
    log = path / label
    log.with_suffix(".cmd.json").write_text(json.dumps(args), encoding="utf-8")
    env = os.environ.copy()
    for key in ("LITE_TEST_LIST", "LITE_TEST_COPIES"):
        env.pop(key, None)
    result = subprocess.run(args, cwd=path, capture_output=True, timeout=90, env=env,
                            stdin=subprocess.DEVNULL)
    log.with_suffix(".stdout").write_bytes(result.stdout)
    log.with_suffix(".stderr").write_bytes(result.stderr)
    log.with_suffix(".exit").write_text(str(result.returncode), encoding="ascii")
    require(result.returncode == code, f"{label} exit {result.returncode}, expected {code}")
    if label not in {"program", "missing"}:
        require(not result.stderr, f"{label} unexpected stderr {result.stderr[:200]}")
    return result


def compare(case, path, exe, index, repeat):
    for i in range(repeat):
        dest = path / f"checker-{index}-{i}"
        case.stage(dest, reverse=i % 2 == 1)
        cmd = [exe, "main.lite", *case.flags]
        if case.info.get("library"):
            cmd.append("--library")
        raw = run(dest, "full", cmd, int(case.bad)).stdout
        rows = lines(raw)
        check_events(case, rows)
        count = run(dest, "count", cmd + ["--count-only"], int(case.bad)).stdout
        require(lines(count) == [rows[-1]], "count-only summary differs")
        if i == 0:
            first = raw
        elif raw != first:
            a, b = first.splitlines(), raw.splitlines()
            j = next((j for j, pair in enumerate(zip(a, b)) if pair[0] != pair[1]),
                     min(len(a), len(b)))
            raise Difference(f"repeat changed line {j + 1}, {a[j:j+1]} vs {b[j:j+1]}")


def check_cli(case, path, exe, old=False, build=False):
    gap = case.info.get("gap") if old else None
    historical = gap == "syntax" or (gap or "").startswith("E")
    bad = case.bad or historical
    action = "build" if build else "api" if case.info.get("library") else "check"
    cmd = [exe, action, "main.lite", *case.flags, "--json"]
    if build:
        cmd.append("--test-runtime")
    report = parse(run(path, action, cmd, int(bad)).stdout)
    require(report["version"] == 1 and report["ok"] is (not bad), "invalid CLI status")
    diagnostics = report["diagnostics"]
    if historical:
        code = "E0005" if gap == "syntax" else gap
        require(any(d["code"] == code for d in diagnostics), f"expected old gap {code}")
    elif bad:
        require(report.get("truncated") is False, "unexpected truncated diagnostics")
        facts = [dict(event="Diagnostic", code=d["code"], related=d.get("related", []),
                      **d["primary"]) for d in diagnostics]
        validate_spans(facts, case.sources)
        for expected in case.diagnostics:
            find_one(expected, facts)
        if not case.syntax:
            require(not any(d["code"].startswith("E00") for d in diagnostics),
                    "unexpected syntax rejection")
    else:
        require(not diagnostics, "positive emitted diagnostics")
        require(report["requires_gc"] is case.info.get("gc", False), "wrong GC summary")
        for field in ("effects", "io"):
            if field in case.info["run"]:
                require(report[field] == case.info["run"][field], f"wrong {field}")
    if gap in {"resolved", "deferred", "first_contract"}:
        dual = gap == "first_contract"
        offset = case.src.index(b"x.Read()") + 2 if dual else 152
        query = [exe, "definition", "main.lite", "--offset", offset, "--json", "--no-gc"]
        response = parse(run(path, "definition", query, int(case.bad)).stdout)
        state = "resolved" if dual else gap
        require(response["resolution"] == state, f"old definition expected {state}")
        if dual:
            first = case.src.split(b"where T : ")[1][:1].decode()
            require(response["symbol"]["qualified"] == f"main.{first}.Read",
                    "expected order-dependent v0.4 binding")
    if bad and build:
        require(not (path / "main.exe").exists() and not (path / ".lite/main/program.ll").exists(),
                "bad program reached code generation")
    return report


def check_runtime(result, target):
    require(result.stdout == target["stdout"].encode(),
            f"stdout {result.stdout!r}, expected {target['stdout']!r}")
    log = result.stderr.decode().splitlines()
    m = log and re.fullmatch(r"lite:alloc calls=(\d+) live=(\d+)", log[-1])
    require(m and int(m[2]) == target["live"], f"bad allocation report {log}")
    calls = int(m[1])
    require(calls == target.get("calls", calls) and calls >= target.get("min_calls", 0),
            f"unexpected allocation count {calls}")
    samples = []
    for line in log[:-1]:
        match = re.fullmatch(r"lite:gc live=(\d+)", line)
        require(match, f"unexpected stderr {line}")
        samples.append(int(match[1]))
    if "gc_live" in target:
        require(samples and samples[-1] == 0 and set(target["gc_live"]) <= set(samples),
                f"unexpected GC live counts {samples}")
        require(max(samples) <= max(target["gc_live"]), f"unexpected GC peak {samples}")
    else:
        require(not samples, "unexpected GC instrumentation")
    return calls


def check_codegen(case, ir, link):
    gc = case.info.get("gc", False)
    target = case.info["run"]
    require("define i32 @main(" in ir and b"program.obj" in link, "missing entry or object")
    require(("lite_gc_" in ir) == (b"gc.obj" in link) == gc, "unexpected GC code or linkage")
    if "effects" in target:
        require((b"fs.obj" in link) == ("fs.read" in target["effects"]), "wrong fs linkage")
    for pattern in target.get("ir", []):
        require(re.search(pattern, ir), f"missing IR pattern {pattern}")


def native(case, path, lite):
    if case.info.get("library"):
        return
    check_cli(case, path, lite, build=True)
    if case.bad:
        return
    target = case.info["run"]
    obj = path / ".lite/main"
    ir = (obj / "program.ll").read_text(encoding="utf-8")
    link = (obj / "program.map").read_bytes().lower().split()
    check_codegen(case, ir, link)
    cmd = [path / "main.exe"]
    if "input" in target:
        check_runtime(run(path, "missing", cmd, target["missing_exit"]), target)
        (path / "input.txt").write_bytes(target["input"].encode())
    return check_runtime(run(path, "program", cmd, target["exit"]), target)


def rejected_builds(folder, compiler, *, selfhost=False):
    """The A04 uncalled type error must block publication even with old output present."""
    sys.dont_write_bytecode = True
    sys.path.insert(0, str(ROOT / "tests/checker"))
    from protocol.suite import unused_error_cases

    for case in unused_error_cases():
        dest = folder / case.name
        for name, data in case.files.items():
            file = dest / name
            file.parent.mkdir(parents=True, exist_ok=True)
            file.write_bytes(data)
        args = [compiler, "build", *case.args, "--json"]
        if selfhost:
            args += ["--json-version", "2", "--no-cache"]
        report = parse(run(dest, "build", args, 1).stdout)
        require(report["version"] == (2 if selfhost else 1) and report["ok"] is False,
                f"{case.name}: false success")
        if selfhost:
            require(report["backend"] == "selfhost" and report["status"] == "source_error"
                    and report["publication"] == "not_published" and not report["output"]
                    and not report["artifacts"] and not report["phases"], f"{case.name}: unexpected build activity")
        facts = [dict(event="Diagnostic", code=d["code"], **d["primary"]) for d in report["diagnostics"]]
        require(len(facts) == 1, f"{case.name}: unexpected diagnostics {facts}")
        find_one(next(p for p in case.expected if p["event"] == "Diagnostic"), facts)
        expected = set(case.files) | {"build.cmd.json", "build.stdout", "build.stderr", "build.exit"}
        actual = {p.relative_to(dest).as_posix() for p in dest.rglob("*") if p.is_file()}
        require(actual == expected and all((dest / n).read_bytes() == b for n, b in case.files.items()),
                f"{case.name}: rejected build changed previous artifacts or inputs: {actual ^ expected}")


def expect_rejection(function, *args):
    try:
        function(*args)
    except ValueError:
        return
    raise Difference(f"{function.__name__} accepted corrupt input {args}")


def self_test(cases):
    box = cases["box"]
    require(len(box.src) == 161 and box.src[148:157] == b"box.Get()", "161-byte case changed")
    require(cases["box_other"].src == box.src.replace(b"4200", b"true")
            and cases["box_args"].src == box.src.replace(b"box.Get()", b"box.Get(1)"),
            "Box variants changed")
    require(cases["batch_strict"].src == cases["batch"].src.replace(b">=", b">"),
            "batch predicate drift")
    require(len(cases["pick_conflict"].src) == 130 and len(cases["loop_backedge"].src) == 193,
            "published offsets changed")
    # A synthetic stream, independent of both checker programs and the fixture parser.
    call = dict(event="Call", file="main.lite", start=148, end=157,
                declaration=dict(file="main.lite", start=33, end=36, kind="method"),
                receiver_type="Box<byte>", receiver_mode="read", result_type="byte", valid=True)
    conv = dict(event="Conversion", file="main.lite", start=148, end=157,
                role="return", kind="numeric_widening", **{"from": "byte", "to": "int"})
    summary = dict(event="Summary", version=1, phase="check", status="ok",
                   errors=0, blocked=0, truncated=False)
    diag = dict(event="Diagnostic", file="main.lite", start=85, end=89, code="E0104")
    valid = [call, conv, summary]
    check_events(box, valid)
    check_events(cases["box_other"], [call, conv, diag, dict(summary, status="error", errors=1)])
    other = cases["box_other"]
    failure = dict(summary, status="error", errors=1)
    for name, count in (("gc_unknown", 0), ("box_dependent", 1)):
        case = cases[name]
        facts = case.expected[:-1]
        check_events(case, [*facts, dict(failure, blocked=count)])
        expect_rejection(check_events, case, [*facts, dict(failure, blocked=1 - count)])
    loop = cases["loop_backedge"]
    move, conflict, _ = loop.expected
    check_events(loop, [move, conflict, failure])
    for wrong in (False, 1, "true"):
        expect_rejection(check_events, loop, [dict(move, backedge=wrong), conflict, failure])
    reader = cases["reader_explicit"]
    head, contract, implementation, _ = reader.expected
    require(reader.src.index(b"Read();") == contract["declaration"]["start"]
            and reader.src.index(b"Read() {") == implementation["declaration"]["start"],
            "Reader contract and concrete implementation must stay distinct")
    incorrect = dict(implementation, declaration=contract["declaration"])
    expect_rejection(check_events, reader, [head, contract, incorrect, summary])
    expect_rejection(check_events, reader, [head, contract, implementation, incorrect, summary])
    for name in ("batch", "batch_strict", "batch_trace"):
        batch = cases[name]
        require(batch.expected[0]["modes"] == ["mut", "read"], f"{name} parameter modes")
        wrong = [dict(row, mode="mut") if row["event"] == "Access" else row
                 for row in batch.expected]
        expect_rejection(check_events, batch, wrong)
    address = cases["gc_address"]
    edge = dict(event="CallEdge", kind="address",
                declaration=dict(file="main.lite", start=50, end=54, kind="function"))
    check_events(address, [edge, *address.expected])
    for mode in ("direct", "indirect"):
        expect_rejection(check_events, address, [edge, dict(edge, kind=mode), *address.expected])
    for case_id, statement in (("fn_break", b"break;"), ("fn_yield", b"yield 1;")):
        case = cases[case_id]
        primary = case.diagnostics[0]
        require(case.src[primary["start"]:primary["end"]] == statement,
                f"{case_id} must include the semicolon")
        end = primary["end"] - 1
        expect_rejection(check_events, case,
                         [dict(primary, end=end), dict(summary, status="error", errors=1)])
    reserve = cases["reserve"]
    check_events(reserve, reserve.expected)
    wrong_order = reserve.expected.copy()
    wrong_order[0], wrong_order[2] = wrong_order[2], wrong_order[0]
    mutations = [
        (box, [call, summary]), (box, [call, call, conv, summary]),
        (box, [call, summary, conv]), (box, [*valid, summary]),
        (box, [dict(call, end=162), conv, summary]),
        (box, [dict(call, valid=1), conv, summary]),
        (box, [dict(call, result_type="int"), conv, summary]),
        (box, [dict(call, declaration=dict(call["declaration"], start=34)), conv, summary]),
        (box, [dict(call, type_id=1), conv, summary]),
        (box, [call, conv, dict(summary, truncated=True)]),
        (box, [call, conv, dict(summary, version=2)]),
        (box, [call, conv, diag, summary]),
        (other, valid),
        (other, [call, conv, diag, dict(summary, errors=1)]),
        (other, [call, conv, dict(diag, code="E0005"), dict(summary, status="error", errors=1)]),
        (reserve, wrong_order),
        (cases["box_receiver"], [call, *cases["box_receiver"].expected]),
    ]
    for case, bad in mutations:
        expect_rejection(check_events, case, bad)
    for bad in (b'{"a":1,"a":2}' + b"\n", b'{}\r\n', b'{}', b"\xef\xbb\xbf{}\n"):
        expect_rejection(lines, bad)
    expect_rejection(validate_spans, dict(file="main.lite", start=1, end=2),
                     {"main.lite": "中".encode()})
    ir = "define i32 @main() {\n%a = call i8 @Box.Get()\n%b = zext i8 %a to i32\nret i32 %b\n}"
    link = [b"program.obj"]
    check_codegen(box, ir, link)
    expect_rejection(check_codegen, box, ir.replace("zext", "sext"), link)
    expect_rejection(check_codegen, box, ir, link + [b"gc.obj"])
    sample = subprocess.CompletedProcess([], 42, b"20\n22\n", b"lite:alloc calls=2 live=0\n")
    check_runtime(sample, cases["loop_reset"].info["run"])
    expect_rejection(check_runtime, sample, cases["loop_break"].info["run"])
    sample.stderr = b"lite:alloc calls=2 live=1\n"
    expect_rejection(check_runtime, sample, cases["loop_reset"].info["run"])


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--case", action="append", default=[], help="case id (repeatable)")
    parser.add_argument("--tag", action="append", default=[], help="A02 etc. (repeatable)")
    parser.add_argument("--list", action="store_true")
    parser.add_argument("--self-test", action="store_true", help="offline mutations, also run by default")
    parser.add_argument("--old", type=Path, nargs="?", const=ROOT / "target/v05/old/lite.exe",
                        help="v0.4 gap checks only")
    parser.add_argument("--checker", "--reference", type=Path, action="append", default=[],
                        help="check one or more independent event producers")
    parser.add_argument("--repeat", type=int, default=2, help="alternate source creation order")
    parser.add_argument("--events", type=Path, help="check a saved JSONL stream for one case")
    parser.add_argument("--lite", type=Path, help="check CLI v1 diagnostics and exit status")
    parser.add_argument("--native", action="store_true", help="also build and execute with --lite")
    parser.add_argument("--native-driver", type=Path, help="also check A04 rejection directly with native.exe")
    args = parser.parse_args()
    if args.native and not args.lite or args.repeat < 1:
        parser.error("--native needs --lite and --repeat must be positive")
    if args.old and (args.lite or args.checker or args.events or args.native_driver):
        parser.error("run historical checks separately")
    catalog = lines((HAND / "cases.jsonl").read_bytes())
    cases = {}
    for item in catalog:
        try:
            cases[item["id"]] = Case(item)
        except (OSError, KeyError, TypeError, ValueError) as error:
            raise Difference(f"{item.get('id')} hand data: {error}") from error
    require(len(cases) == len(catalog), "duplicate case")
    require(set(cases) == {p.name for p in HAND.iterdir() if p.is_dir()}, "case directory mismatch")
    self_test(cases)
    for case in cases.values():
        control = case.info.get("run", {}).get("allocation_control")
        if control:
            require(control in cases and not cases[control].bad and control != case.name,
                    f"bad allocation control for {case.name}")
    names = set(args.case) or set(cases)
    tags = set(args.tag)
    require(names <= cases.keys(), f"unknown cases {names - cases.keys()}")
    available = {tag for case in cases.values() for tag in case.info["tags"]}
    require(tags <= available, f"unknown tags {tags - available}")
    selected = [c for c in cases.values() if c.name in names and
                (not tags or tags.intersection(c.info["tags"]))]
    require(selected, "no cases selected")
    if args.list:
        for case in selected:
            print(case.name, "error" if case.bad else "ok", *case.info["tags"])
        return
    if args.events:
        require(len(selected) == 1, "--events needs one case")
        check_events(selected[0], lines(args.events.read_bytes()))
        print(f"{selected[0].name} saved events passed")
    if not (args.old or args.lite or args.checker or args.native_driver):
        print(f"offline hand checks passed ({len(cases)} cases, {sum(c.bad for c in cases.values())} negative)")
        return
    WORK.mkdir(parents=True, exist_ok=True)
    folder = Path(tempfile.mkdtemp(dir=WORK))
    print(f"evidence {folder}", flush=True)
    calls = {}
    subject = "A04"
    try:
        if args.native_driver:
            rejected_builds(folder / "selfhost", args.native_driver.resolve(), selfhost=True)
            print("A04 native rejection passed (clean and stale)")
            if not args.lite and not args.checker:
                return
        if args.native:
            for case in selected.copy():
                control = case.info.get("run", {}).get("allocation_control")
                if control and cases[control] not in selected:
                    selected.append(cases[control])
        for case in selected:
            subject = case.name
            dest = folder / case.name
            case.stage(dest)
            if args.old or args.lite:
                exe = (args.old or args.lite).resolve()
                check_cli(case, dest, exe, old=bool(args.old))
                if args.native:
                    calls[case.name] = native(case, dest, exe)
            for index, checker in enumerate(args.checker):
                compare(case, dest, checker.resolve(), index, args.repeat)
        if args.native:
            for case in selected:
                subject = case.name
                control = case.info.get("run", {}).get("allocation_control")
                if control:
                    require(calls[case.name] <= calls[control],
                            f"{calls[case.name]} allocations vs {control} {calls[control]}")
            if not args.case and not args.tag:
                subject = "A04"
                rejected_builds(folder / "seed", args.lite.resolve())
    except (ValueError, OSError, KeyError, TypeError, subprocess.TimeoutExpired) as error:
        note = f"{subject} first difference: {error}"
        (folder / "difference.txt").write_text(note, encoding="utf-8")
        raise Difference(note) from error
    label = "v0.4 baseline" if args.old else "hand comparison"
    print(f"{label} passed ({len(selected)} cases)")


if __name__ == "__main__":
    try:
        main()
    except (ValueError, OSError, KeyError, TypeError) as error:
        sys.exit(str(error))
