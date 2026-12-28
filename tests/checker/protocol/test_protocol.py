"""Authored wire fixtures and negative controls, independent of both programs."""

import copy
import io
import json
import unittest

from .compare import assertions, difference, matches, project, summary_difference
from .suite import HERE, integration_cases, integration_stats, negative_cases
from .verify import Inputs, Invalid, SCHEMA, type_name, validate


SOURCE = """// 蓝
byte Read() { return b'A'; }
int Main() {
    var a = ListBuilder<int>();
    let n = 1;
    a.Add(n);
    return Read();
}
int Spare() { return false; }
""".encode()


def pos(word, after=""):
    start = SOURCE.index(word.encode(), SOURCE.index(after.encode()) + len(after.encode()))
    return dict(file="main.lite", start=start, end=start + len(word.encode()))


def event(kind_name, at, **payload):
    return dict(event=kind_name, targets=["main"], **at, **payload)


def fixture():
    rows = []
    for name, t in [("Read", "byte"), ("Main", "int"), ("Spare", "int")]:
        rows.append(event("Declaration", pos(name), kind="function", name=name, type=t, mode="read",
                          public=False, type_parameters=[], parameters=[], constraints=[], throws=""))
    rows.append(event("Declaration", pos("a", "var "), kind="local", name="a", mode="mut",
                      public=False, type="ListBuilder<int>"))
    main = dict(**pos("Main"), module="main", kind="function")
    read = dict(**pos("Read"), module="main", kind="function")
    local = dict(**pos("a", "var "), module="main", kind="local")
    body = dict(file="main.lite", start=SOURCE.index(b"int Main"), end=SOURCE.index(b"int Spare") - 1)
    rows.append(event("Body", body, status="known", declaration=main))
    rows.append(event("Body", pos("byte Read() { return b'A'; }"), status="known", declaration=read))
    call = pos("Read()", "return ")
    rows.append(event("Expression", call, role="return", status="known", type="byte", expected="int"))
    rows.append(event("Conversion", call, role="return", kind="numeric_widening",
                      **{"from": "byte", "to": "int"}))
    rows.append(event("Binding", pos("Add"), role="call", status="known", reason="", contracts=[],
                      declaration={"builtin": "ListBuilder<int>.Add"}))
    args = dict(receiver_type="", owner_arguments=[], type_arguments=[])
    rows.append(event("Call", call, declaration=read, contracts=[], receiver_mode="read",
                      modes=[], result_type="byte", throws="", valid=True, **args))
    for i, mode in enumerate(("reserve", "activate")):
        rows.append(event("Access", pos("a", "let n"), mode=mode, path="a", declaration=local,
                          related=None, ordinal=i))
    for i, path in enumerate(("a", "n")):
        rows.append(event("Cleanup", pos("return Read();"), exit="return", action="drop", path=path,
                          origin=pos(path, "var " if path == "a" else "let "), ordinal=i, owner="caller"))
    for name, d in (("Main", main), ("Read", read)):
        rows.append(event("Instance", pos(name), declaration=d, **args))
    rows.append(event("CallEdge", call, caller=main, declaration=read, caller_arguments=[],
                      arguments=[], kind="direct"))
    for name, d in (("Main", main), ("Read", read)):
        rows.append(event("Effects", pos(name), declaration=d, **args, io=[], effects=[], requires_gc=False,
                          status="known", path=[]))
    rows.append(event("Diagnostic", pos("false"), code="E0104", reason="type_mismatch", related=[pos("Spare")]))
    return rows


def summary(rows):
    counts = {e: sum(r["event"] == e for r in rows) for e in SCHEMA}
    return dict(event="Summary", counts=counts, errors=counts["Diagnostic"], blocked=0, targets=["main"],
                version=1, files=1, phase="check", truncated=False, status="error" if counts["Diagnostic"] else "ok",
                stats=dict(types=3, type_args=1, hits=4, blocks=3))


def wire(rows):
    return b"".join((json.dumps(r) + "\n").encode() for r in rows)


def one(rows, kind):
    return next(r for r in rows if r["event"] == kind)


def check(data, exit_code=1, targets=("main",), count_only=False, *, src=SOURCE, library=False):
    inputs = Inputs({"main.lite": src}, {"main.lite": "main"}, {t: {"main.lite"} for t in targets})
    return validate(io.BytesIO(data), inputs, exit_code, count_only=count_only, library=library)


class ProtocolTests(unittest.TestCase):
    def setUp(self):
        self.rows = fixture()
        self.summary = summary(self.rows)
        self.data = wire(self.rows + [self.summary])

    def reject(self, data, *args, **opts):
        with self.assertRaises(Invalid):
            check(data, *args, **opts)

    def test_detail_and_count_only(self):
        self.assertEqual(check(self.data), (self.rows, self.summary))
        self.assertEqual(check(wire([self.summary]), count_only=True), ([], self.summary))
        self.reject(self.data, count_only=True)
        self.reject(self.data, 0)
        self.reject(self.data, 2)
        self.reject(self.data, 3)
        self.reject(wire([self.summary]))

    def test_variant_owner_and_payload(self):
        src = b"pub enum Flag { Off, On // value\n (int) }\npub enum Other { NoneHere }\n"
        rows = []
        for name, owner, payload in [("Flag", "Flag", None), ("Off", "Flag", ""),
                                     ("On", "Flag", "int"), ("Other", "Other", None),
                                     ("NoneHere", "Other", "")]:
            i = src.index(name.encode())
            at = dict(file="main.lite", start=i, end=i + len(name))
            info = (dict(kind="enum", type_parameters=[], constraints=[]) if payload is None
                    else dict(kind="variant", payload=payload))
            rows.append(event("Declaration", at, name=name, type=owner, mode="read", public=True, **info))
        check(wire(list(reversed(rows)) + [summary(rows)]), 0, src=src, library=True)
        for index, key, value in [(0, "payload", ""), (1, "payload", "bool"), (2, "payload", ""),
                                  (2, "payload", "byte"), (2, "payload", None), (2, "payload", 1),
                                  (2, "payload", "Option<>"), (2, "type", "int"), (2, "type", ""),
                                  (4, "type", "Flag")]:
            with self.subTest(index=index, key=key, value=value):
                bad = copy.deepcopy(rows)
                bad[index][key] = value
                self.reject(wire(bad + [summary(bad)]), 0, src=src, library=True)
        for index in (1, 2):
            bad = copy.deepcopy(rows)
            del bad[index]["payload"]
            self.reject(wire(bad + [summary(bad)]), 0, src=src, library=True)
        bad = rows[1:]
        self.reject(wire(bad + [summary(bad)]), 0, src=src, library=True)

    def test_integration_inventory_and_modes(self):
        cases = list(integration_cases())
        self.assertEqual([sum(c.exit_code == code for c in cases) for code in (0, 1)], [15, 13])
        for case in cases:
            with self.subTest(case=case.name):
                filename = case.name.removeprefix("integration-") + ".lite"
                self.assertEqual(case.files, {"main.lite": (HERE / "integration" / filename).read_bytes()})
                self.assertEqual(case.args, ["main.lite", "--no-gc"])
                self.assertEqual(case.inputs.targets, {"main": {"main.lite"}})
                self.assertEqual(case.exit_code, case.metadata["intent"]["check"])
                if case.exit_code == 1:
                    self.assertTrue(assertions([], case.expected[-1], case.expected, case.metadata))
                    syntax = [event("Diagnostic", pos("Main"), code="E0005")]
                    self.assertTrue(assertions(syntax, case.expected[-1], case.expected, case.metadata))

    def test_integration_statistics_separate_exit_and_facts(self):
        both = {side: {"runs": {"detail": {"exit": 0}}} for side in ("checker", "reference")}
        missing = {"checker": {"runs": {}}, "reference": {"runs": {"detail": {"exit": 1}}}}
        records = [
            dict(case="integration-a", expected_exit=0, ok=False, compared=["main"], sides=both),
            dict(case="integration-b", expected_exit=1, ok=False, compared=[], sides=missing),
            dict(case="hand-c", expected_exit=0, ok=True, compared=["main"], sides=both),
        ]
        stats = integration_stats(records)
        self.assertEqual(stats["positive"], dict(total=1, passed=0, compared=1, failed=["integration-a"],
                                                checker_check_matched=1, reference_check_matched=1))
        self.assertEqual(stats["negative"], dict(total=1, passed=0, compared=0, failed=["integration-b"],
                                                checker_check_matched=0, reference_check_matched=1))

    def test_move_backedge_requires_conflict_in_same_target(self):
        at = pos("a", "let n")
        move = event("Access", at, mode="move", path="a", declaration=None, related=at,
                     ordinal=0, backedge=True)
        diagnostic = event("Diagnostic", at, code="E0205", reason="moved", related=[at])
        rows = [move, diagnostic]
        check(wire(rows + [summary(rows)]))
        for value in (False, 1, None, "true"):
            self.reject(wire([dict(move, backedge=value), diagnostic, summary(rows)]))
        self.reject(wire([dict(move, mode="reserve"), diagnostic, summary(rows)]))
        self.reject(wire([dict(move, targets=["a"]), dict(diagnostic, targets=["b"]),
                          dict(summary(rows), targets=["a", "b"])]), targets=("a", "b"))
        self.reject(wire([move, summary([move])]), 0)
        del move["backedge"]
        self.reject(wire(rows + [summary(rows)]))
        # A previous move at a different source position does not imply a loop.
        check(wire([move, dict(diagnostic, related=[pos("a", "var ")]), summary(rows)]))

    def test_library_roots_and_unknown_calls(self):
        src = b"pub int Fee() { return 3; }"
        at = dict(file="main.lite", start=8, end=11)
        decl = dict(**at, kind="function", module="main")
        args = dict(declaration=decl, receiver_type="", owner_arguments=[], type_arguments=[])
        rows = [
            event("Declaration", at, name="Fee", kind="function", type="int", mode="read", public=True,
                  type_parameters=[], constraints=[], parameters=[], throws=""),
            event("Body", dict(file="main.lite", start=0, end=len(src)), declaration=decl, status="known"),
            event("Expression", dict(file="main.lite", start=23, end=24), type="int", expected="int",
                  role="return", status="known"),
            event("Instance", at, **args),
            event("Effects", at, **args, io=[], effects=[], requires_gc=False, path=[], status="known"),
        ]
        data = wire(rows + [summary(rows)])
        check(data, 0, src=src, library=True)
        self.reject(data, 0, src=src)
        self.reject(wire(rows[:-2] + [summary(rows[:-2])]), 0, src=src, library=True)
        no_body = rows[:1] + rows[2:]
        self.reject(wire(no_body + [summary(no_body)]), 0, src=src, library=True)
        self.assertTrue(any("--library" in c.args and "--project" in c.args for c in negative_cases()))

        src = b"pub int Fee(fn() -> int f) { return f(); }"
        call = dict(file="main.lite", start=src.index(b"f();"), end=src.index(b"f();") + 3)
        rows[0]["parameters"] = [dict(mode="read", type="fn() -> int")]
        rows[1].update(end=len(src))
        rows[2].update(call)
        rows[-1]["status"] = "blocked"
        rows.insert(-1, event("CallEdge", call, kind="indirect", caller=decl, caller_arguments=[],
                              declaration=None, arguments=[]))
        rows.append(event("Diagnostic", call, code="E0501", reason="unknown_target", related=[]))
        check(wire(rows + [summary(rows)]), src=src, library=True)
        rows[-1].update(at)
        self.reject(wire(rows + [summary(rows)]), src=src, library=True)
        rows[-1].update(call, code="E0102")
        self.reject(wire(rows + [summary(rows)]), src=src, library=True)

    def test_capture_and_nested_locations(self):
        src = b"int Main() { let n = 1; return Apply([n] x => x + n); }"
        start = src.index(b"[")
        end = src.index(b")", start)
        at = dict(file="main.lite", start=start, end=end)
        name = src.index(b"n =")
        ref = dict(file="main.lite", start=name, end=name + 1)
        main = dict(file="main.lite", start=4, end=8)
        decl = dict(module="main", kind="function", **main)
        instance = dict(receiver_type="", owner_arguments=[], type_arguments=[], declaration=decl)
        rows = [
            event("Declaration", main, name="Main", kind="function", type="int", mode="read",
                  public=False, parameters=[], throws="", constraints=[], type_parameters=[]),
            event("Declaration", ref, name="n", kind="local", type="int", mode="read", public=False),
            event("Body", dict(file="main.lite", start=0, end=len(src)), declaration=decl, status="known"),
            event("Body", at, status="known", declaration=dict(**at, kind="lambda", module="main")),
            event("Expression", at, status="known", type="borrow fn(int) -> int", expected="", role="argument"),
            event("Capture", dict(file="main.lite", start=start + 1, end=start + 2), mode="read",
                  declaration=dict(**ref, kind="local", module="main"), **{"lambda": at}),
            event("Instance", main, **instance),
            event("Effects", main, **instance, io=[], effects=[], requires_gc=False, path=[], status="known"),
        ]
        inputs = Inputs({"main.lite": src}, {"main.lite": "main"}, {"main": {"main.lite"}})
        validate(io.BytesIO(wire(rows + [summary(rows)])), inputs, 0)
        for key in one(rows, "Capture"):
            bad = copy.deepcopy(rows)
            del one(bad, "Capture")[key]
            with self.assertRaises(Invalid):
                validate(io.BytesIO(wire(bad + [summary(rows)])), inputs, 0)
        one(rows, "Capture")["lambda"] = ref
        with self.assertRaises(Invalid):
            validate(io.BytesIO(wire(rows + [summary(rows)])), inputs, 0)

    def test_framing_and_duplicate_json_properties(self):
        for malformed in [b"", self.data[:-1], b"\xef\xbb\xbf" + self.data, self.data + b"\n",
                          self.data.replace(b"\n", b"\r\n"), b"\xff\n", b"[]\n", wire(self.rows),
                          self.data + self.data, self.data + wire([self.summary]),
                          self.data.replace(b'"version": 1', b'"version": 1, "version": 1'),
                          self.data.replace(b'"hits": 4', b'"hits": 4, "hits": 4'),
                          self.data.replace(b'"hits": 4', b'"hits": 4.0'),
                          self.data.replace(b'"hits": 4', b'"hits": NaN')]:
            self.reject(malformed)

    def test_each_required_field_and_extra_field(self):
        stream = self.rows + [self.summary]
        for i, row in enumerate(stream):
            for k in row:
                with self.subTest(event=row["event"], field=k):
                    bad = copy.deepcopy(stream)
                    del bad[i][k]
                    self.reject(wire(bad))
            bad = copy.deepcopy(stream)
            bad[i]["internal_id"] = 0
            self.reject(wire(bad))

    def test_values_ranges_and_references(self):
        for kind, update in [
            ("Declaration", dict(name="Wrong")), ("Declaration", dict(type="Pair<int,string>")),
            ("Declaration", dict(public=0)), ("Declaration", dict(parameters=[{"mode": "mut"}])),
            ("Declaration", dict(type_parameters=[{"name": "T", "borrow": 0}])),
            ("Declaration", dict(constraints=["Bad"])), ("Body", dict(start=-1)),
            ("Expression", dict(start=True)), ("Expression", dict(start=4)),
            ("Expression", dict(file="../main.lite")), ("Expression", dict(end=len(SOURCE) + 1)),
            ("Expression", dict(role="other")), ("Expression", dict(status="ok")),
            ("Call", dict(valid=1)), ("Call", dict(modes=["other"])),
            ("Binding", dict(reason="bad")), ("Binding", dict(declaration=None)),
            ("Binding", dict(targets=[])), ("Binding", dict(targets=["main", "main"])),
            ("Binding", dict(targets=["extra"])), ("Call", dict(type_arguments=[0])),
            ("Conversion", dict(to="bool")), ("Conversion", dict(kind="identity")),
            ("Access", dict(mode="jump")), ("Access", dict(related=dict(pos("Main"), end=500))),
            ("Access", dict(mode="activate")), ("Access", dict(backedge=1)),
            ("Cleanup", dict(action="move")), ("Cleanup", dict(owner="nobody")),
            ("Cleanup", dict(ordinal=1)), ("Instance", dict(receiver_type="int")),
            ("CallEdge", dict(kind="call")), ("CallEdge", dict(declaration=None)),
            ("CallEdge", dict(arguments=["int"])), ("CallEdge", dict(caller_arguments=["int"])),
            ("CallEdge", dict(caller=dict(**pos("Main"), module="bad", kind="function"))),
            ("Effects", dict(io=["stdout", "stdin"])), ("Effects", dict(effects=["a", "a"])),
            ("Effects", dict(path=[dict(pos("Main"), file="unknown")])),
            ("Diagnostic", dict(code="E12")), ("Diagnostic", dict(reason="")),
            ("Diagnostic", dict(related=[dict(pos("Read"), start=4)])),
            ("Summary", dict(phase="names")), ("Summary", dict(version=True)),
            ("Summary", dict(status="ok")), ("Summary", dict(files=0)),
            ("Summary", dict(blocked=1)), ("Summary", dict(errors=0)),
            ("Summary", dict(truncated=True)), ("Summary", dict(stats=dict(self.summary["stats"], blocks=-1))),
            ("Summary", dict(counts=dict(self.summary["counts"], Capture=False))),
            ("Summary", dict(counts=dict(self.summary["counts"], Access=1))),
        ]:
            with self.subTest(event=kind, update=update):
                rows = fixture() + [self.summary.copy()]
                one(rows, kind).update(update)
                self.reject(wire(rows))

    def test_type_syntax_and_semantic_identity(self):
        for name in ["Shared<Node>?", "Option<Option<byte>>", "Pair<left.Id, right.Id>",
                     "borrow mut fn(mut int, move Bag<T>) -> void throws Fault"]:
            type_name(name)
        for name in ["int?", "Shared<Node>??", "Pair<,>", "Pair<int,string>", "std.io.InputError",
                     "fn(byte)->int", "borrow fn(x: int) -> int", "5", "", "fn(, ) -> byte"]:
            with self.subTest(name=name), self.assertRaises(Invalid):
                type_name(name)

    def test_missing_facts_and_substitution_identity(self):
        rows = self.rows[:-1]
        for e in ("Body", "Expression", "Instance", "Effects"):
            bad = [r for r in rows if r["event"] != e]
            self.reject(wire(bad + [summary(bad)]), 0)
        bad = fixture()
        call = one(bad, "Call")
        call["valid"] = False
        self.reject(wire(bad + [summary(bad)]))
        bad = fixture()
        effect = one(bad, "Effects")
        effect.update(status="blocked")
        bad.insert(bad.index(effect) + 1, dict(effect, status="known"))
        self.reject(wire(bad + [summary(bad)]))

    def test_cross_target_references_are_not_union_scoped(self):
        rows = [dict(r, targets=["a", "b"]) for r in self.rows]
        rows[0]["targets"] = ["a"]
        self.reject(wire(rows + [dict(summary(rows), targets=["a", "b"])]), targets=("a", "b"))
        rows[0]["targets"] = ["b", "a"]
        self.reject(wire(rows + [dict(summary(rows), targets=["a", "b"])]), targets=("a", "b"))
        for r in rows:
            r["targets"] = ["a", "b"]
        inputs = Inputs({"main.lite": SOURCE}, {"main.lite": "main"}, {"a": {"main.lite"}, "b": set()})
        with self.assertRaises(Invalid):
            validate(io.BytesIO(wire(rows + [dict(summary(rows), targets=["a", "b"])])), inputs, 1)

    def test_duplicates_and_order_even_with_recount(self):
        for i, row in enumerate(self.rows):
            bad = self.rows[:i] + [row] + self.rows[i:]
            self.reject(wire(bad + [summary(bad)]))
        for e in ("Access", "Cleanup"):
            bad = fixture()
            i = bad.index(one(bad, e))
            bad[i], bad[i+1] = bad[i+1], bad[i]
            self.reject(wire(bad + [summary(bad)]))
        bad = self.rows + [dict(self.rows[-1], **pos("Read"))]
        self.reject(wire(bad + [summary(bad)]))
        self.reject(wire(list(reversed(self.rows)) + [self.summary]))

    def test_false_success(self):
        rows = self.rows[:-1]
        check(wire(rows + [summary(rows)]), 0)
        for e, changes in [("Body", dict(status="unchecked")), ("Effects", dict(status="blocked")),
                           ("Expression", dict(status="error")), ("Call", dict(valid=False)),
                           ("Effects", dict(requires_gc=True))]:
            bad = copy.deepcopy(rows)
            one(bad, e).update(changes)
            self.reject(wire(bad + [summary(bad)]), 0)
        self.reject(wire([summary([])]), 0)
        self.reject(wire(rows + [dict(summary(rows), truncated=True)]), 0)
        binding = one(rows, "Binding")
        binding.update(status="blocked", reason="receiver_type", declaration=None)
        self.reject(wire(rows + [dict(summary(rows), blocked=1)]), 0)
        check(wire(rows + [dict(summary(rows), blocked=1, status="error")]), 1)

    def test_merge_and_target_coverage(self):
        merged = [dict(r, targets=["a", "b"]) for r in self.rows]
        split = [dict(r, targets=[t]) for r in self.rows for t in ("a", "b")]
        for rows in (merged, split):
            check(wire(rows + [dict(summary(rows), targets=["a", "b"])]), targets=("a", "b"))
        for t in ("a", "b"):
            self.assertEqual(project(merged, t), project(split, t))
        one(split, "Access")["path"] = "other"
        self.assertIsNotNone(difference(project(merged, "a")[0], project(split, "a")[0]))
        self.assertEqual(project(merged, "b"), project(split, "b"))
        split.insert(0, merged[0])
        self.reject(wire(split + [dict(summary(split), targets=["a", "b"])]), targets=("a", "b"))
        self.assertFalse(summary_difference(summary(merged), summary(split)))

    def test_semantic_order_never_sorted_away(self):
        for e, key in (("Access", "mode"), ("Cleanup", "path")):
            bad = fixture()
            a, b = [r for r in bad if r["event"] == e]
            a[key], b[key] = b[key], a[key]
            diff = difference(project(self.rows, "main")[0], project(bad, "main")[0])
            self.assertEqual(diff["first_fields"], [e + "." + key])
        bad = fixture()
        bad[0], bad[1] = bad[1], bad[0]
        self.assertEqual(project(self.rows, "main"), project(bad, "main"))
        lines = project(self.rows, "main")[0]
        self.assertEqual(difference(lines, lines[:-1])["first_fields"], ["Diagnostic.presence_or_order"])
        fewer = project([r for r in self.rows if r["event"] != "Conversion"], "main")[0]
        for a, b in [(lines, fewer), (fewer, lines)]:
            self.assertEqual(difference(a, b)["first_fields"], ["Conversion.presence_or_order"])

    def test_partial_patterns(self):
        p = {"event": "Access", "mode": "reserve"}
        q = {"event": "Access", "mode": "activate"}
        meta = {"ordered": ["Access"]}
        self.assertFalse(assertions(self.rows, self.summary, [p, q], meta))
        for items in ([q, p], [q, q], [{"event": "Access"}], [dict(q, mode="write")]):
            self.assertTrue(assertions(self.rows, self.summary, items, meta))
        self.assertTrue(assertions(self.rows, self.summary, [], {"absent": [p]}))
        self.assertFalse(matches(True, 1))
        self.assertFalse(matches(["int", "byte"], ["byte", "int"]))
        self.assertTrue(matches(self.rows[-1], {"event": "Diagnostic", "related": [pos("Spare")],
                                               "start": 0, "end": len(SOURCE), "$within": True}))
        self.assertFalse(matches({"kind": "address"}, {"$execution": True}))
        self.assertTrue(matches({"kind": "indirect"}, {"$execution": True}))
