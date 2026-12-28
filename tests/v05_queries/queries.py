"""Hand expectations for the query surface and its v1 projections."""

import shutil

from harness import MAIN, OLD, V2, control, eq, fields, known, one, require, semantic_fixes, site

PICK = """T Pick<T>(T a, T b) { return a; }

int Other() { return 4200; }

int Main() {
    let value = Pick(b'A', 66);
    return value;
}
"""
LOOP = """void Take(move ListBuilder<int> b, int n) {
    print($"{n}");
}

int Main() {
    var b = ListBuilder<int>();
    foreach (let n in [20, 22]) {
        Take(move b, n);
    }
    return 42;
}
"""
PROJECT = "--project lite.toml --all-targets"
LIB = "src/lib/lib.lite"
SECOND = "src/second/main.lite"
PAIR = ("void Pair(mut int a, int b) { a += b; }\n"
        "int Main() { var x = 1; Pair(mut x, x); return x; }\n")


def project(t):
    t.write('[project]\nname = "duo"\nsource = "src"\n[targets]\n'
            'first = "first"\nsecond = "second"\n', "lite.toml")
    t.write("pub T Echo<T>(T x) { return x; }\npub T Send<T>(T x) { return Echo(x); }\n", LIB)
    t.write("import lib;\nint Main() { return lib.Send(1) + lib.Send(b'B'); }\n",
            "src/first/main.lite")
    t.write("import lib;\nint Main() { return lib.Send(b'A'); }\n", SECOND)


def A22_box(t):
    source = control("box")
    eq(len(source), 161)
    for bad in (False, True):
        t.write(source.replace(b"4200", b"true") if bad else source)
        rc = int(bad)
        check = t.cli("check main.lite" + V2, rc)
        if bad:
            fields(one(check["diagnostics"], code="E0104"), primary=site(85, 89))
        for cmd in ("type main.lite --offset 152", "type main.lite --span 148..157 --why"):
            j = t.cli(cmd, rc)
            fields(j, snapshot=check["snapshot"], resolution="resolved",
                   coverage=dict(complete=not bad), diagnostics=check["diagnostics"])
            r = j["result"]
            fields(r, actual=known("byte"), expected=known("int"), converted=known("int"),
                   definition=site(33, 36), conversion={"from": "byte", "to": "int",
                                                       "kind": "numeric_widening"},
                   call=dict(member="Box<byte>.Get", receiver_mode="read",
                             owner_type_arguments=["byte"], valid=True, site=site(148, 157)))
        fields(one(r["evidence"], rule="initializer"), **site(120, 135), type="Box<byte>")
        fields(one(r["evidence"], rule="receiver_substitution"), parameter="T", type="byte")
        fields(one(r["evidence"], rule="return_type"), site=site(93, 96), type="int")
        for query in ("resolve", "definition"):
            d = t.cli(query + " main.lite --offset 152" + V2, rc)
            fields(d["result"]["symbol"], name="Get", definition=site(33, 36))
        t.text(cmd, rc, "Box<byte>.Get", "numeric_widening", "receiver_substitution",
               "[33,36)", "[120,135)", "[93,96)", "byte", "int", * (["E0104"] if bad else []))


def A23_invalid_call(t):
    source = control("box")
    t.write(source.replace(b"box.Get()", b"box.Get(1)"))
    cmd = "type main.lite --offset 152 --why"
    r = t.cli(cmd, 1)["result"]
    fields(r, definition=site(33, 36), diagnostic=dict(code="E0109"),
           call=dict(valid=False, status="error", signature=dict(params=[])))
    require(not r.get("instances"), "invalid call acquired an executable instance")
    t.write(source.replace(b"Box<byte>(b'*')", b"42".ljust(15)))
    r = t.cli(cmd, 1)["result"]
    fields(r, actual=dict(status="error"), conversion=dict(status="blocked"),
           diagnostic=dict(code="E0108", primary=site(152, 155)),
           call=dict(receiver_type="int", valid=False))
    require(not r.get("definition") and not r.get("converted"), "stale method or value")
    t.write("int Main() { return 42; }\n")
    j = t.cli("ownership main.lite --offset 4", 1)
    fields(j, diagnostics=[], coverage=dict(complete=True),
           result=dict(actual=known("fn() -> int"), ownership=dict(status="unchecked")))


def A22_unicode(t):
    source = 'int Main() { let msg = "中🌱"; return 42; } // msg\r\n'.encode()
    t.write(source)
    fields(t.cli("type main.lite --span 23..32")["result"],
           actual=known("string"), selected=site(23, 32))
    for arg in ("--span 23..25", "--span 29..32", "--offset 26", "--offset 28",
                "--offset 23 --span 23..32"):
        t.cli("type main.lite " + arg, 2)
    for arg in ("--offset 22", f"--offset {source.rindex(b'msg')}", "--span 22..32"):
        fields(t.cli("type main.lite " + arg, 1), resolution="missing",
               result=dict(selected=None), coverage=dict(complete=True))


def A22_contextual(t):
    t.write("int Main() { let x: List<int> = []; let y: int? = None; return 42; }\n")
    for i, end, ty, decl in [(32, 34, "List<int>", site(20, 29)), (50, 54, "Option<int>", site(43, 47))]:
        r = t.cli(f"type main.lite --span {i}..{end} --why")["result"]
        fields(r, actual=dict(origin="context", **known(ty)), expected=known(ty),
               conversion=dict(kind="contextual", to=ty))
        require(not r["conversion"].get("from"), "invented an original type")
        fields(one(r["evidence"], rule="local_annotation"), site=decl)


def A22_contracts(t):
    for order in (b"A, B", b"B, A"):
        t.write(control("multi").replace(b"where T : A, B", b"where T : " + order))
        r = t.cli("type main.lite --offset 146 --why")["result"]
        fields(r, actual=known("int"), call=dict(valid=True, receiver_type="T"))
        legacy = t.cli("definition main.lite --offset 146", 1)
        fields(legacy, resolution="ambiguous")
        require(not legacy.get("symbol"), "silently picked one contract")
        eq(len(legacy["candidates"]), 2)
        eq(len(r["call"]["contracts"]), 2)
        for owner, start in [("A", 18), ("B", 46)]:
            name = f"main.{owner}.Read"
            fields(one(r["call"]["contracts"], qualified=name), **site(start, start+4))
            fields(one(legacy["candidates"], qualified=name), definition=site(start, start+4))
            refs = t.cli(f"references main.lite --offset {start}")["references"]
            fields(one(refs, start=146), role="call", **site(146, 150))
        eq(len(r["instances"]), 1)
        fields(r["instances"][0], declaration="X.Read", definition=site(80, 84),
               caller=dict(declaration="Run", function_type_arguments=["X"]))


def A22_targets(t):
    project(t)
    cmd = f"type {PROJECT} --file {LIB} --offset 61 --why"
    all_targets = t.cli(cmd)
    fields(all_targets, targets=["first", "second"], coverage=dict(scope="project", complete=True))
    rows = all_targets["result"]["by_target"]
    require(isinstance(rows, dict), "by_target must be keyed by target name")
    eq(set(rows), {"first", "second"}, "by_target keys")
    for target, expected in (("first", ["byte", "int"]), ("second", ["byte"])):
        single = t.cli(cmd.replace("--all-targets", "--target " + target))
        fields(single, targets=[target], coverage=dict(scope="target", complete=True))
        for r in (rows[target], single["result"]):
            fields(r, target=target, actual=known("T"), definition=site(6, 10, LIB),
                   call=dict(function_type_arguments=["T"], site=site(61, 68, LIB)))
            eq(sorted(i["function_type_arguments"] for i in r["instances"]), [[x] for x in expected])
            for instance in r["instances"]:
                fields(instance, declaration="lib.Echo", caller=dict(
                    declaration="lib.Send", function_type_arguments=instance["function_type_arguments"]))


def A22_dispatch(t):
    source = control("sample")
    t.write(source)
    r = t.cli("type main.lite --offset 409 --why")["result"]
    fields(r, definition=site(33, 39), call=dict(receiver_mode="mut", receiver_type="S"))
    fields(one(r["call"]["contracts"], qualified="main.Sink.Report"), **site(33, 39))
    fields(one(r["instances"], declaration="Total.Report"), definition=site(120, 126),
           caller=dict(declaration="Batch.ReportTo", owner_type_arguments=["int"],
                       function_type_arguments=["Total"]))
    for writable in (True, False):
        if not writable:
            t.write(source.replace(b"var total", b"let total"))
        r = t.cli("ownership main.lite --offset 615", int(not writable))["result"]
        fields(r, actual=known("Total"), expected=known("Total"),
               call=dict(owner_type_arguments=["int"], method_type_arguments=["Total"],
                         valid=writable, member="Batch<int>.ReportTo"),
               ownership=dict(mutable_binding=writable, argument_mode="mut",
                              status="known" if writable else "error"))
        constraint = one(r["evidence"], rule="constraint", parameter="S")
        fields(constraint, required="Sink<int>", type="Total", site=site(298, 305))
        fields(one(constraint["implements"], interface="Sink<int>"), site=site(73, 82))
        fields(one(r["captures"], name="limit"), mode="read", definition=site(518, 523),
               site=site(623, 628), borrow_until=site(596, 648))
        if not writable:
            fields(r["diagnostic"], code="E0201")
            fields(one(r["evidence"], rule="readonly_binding"), site=site(574, 579))


def A25_nested(t):
    t.write("import math;\nimport other;\nint Main() {\n    let x = math.Sum(10, 12);\n"
            "    return math.Sum(x, other.Sum(8, 12));\n}\n")
    for file in ("math.lite", "other.lite"):
        t.write("pub int Sum(int a, int b) { return a + b; }\n", file)
    for i, file, uses in [(57, "math.lite", [57, 86]), (86, "math.lite", [57, 86]),
                          (99, "other.lite", [99])]:
        for suffix in ("", V2):
            for kind in ("references", "definition"):
                j = t.cli(f"{kind} main.lite --offset {i}" + suffix)
                r = j["result"] if suffix else j
                fields(j, resolution="resolved", coverage=dict(scope="entry", complete=True))
                fields(r["symbol"], definition=site(8, 11, file), name="Sum")
                if kind == "references":
                    eq([x["start"] for x in r["references"]], uses)
                    for ref in r["references"]:
                        fields(ref, **site(ref["start"], ref["start"]+3), role="call")
        r = t.cli(f"type main.lite --offset {i} --why")["result"]
        fields(r, actual=known("int"), definition=site(8, 11, file))
    r = t.cli("type main.lite --offset 103 --why")["result"]
    fields(r, selected=dict(**site(103, 104), parent=site(93, 109)),
           actual=known("int"), expected=known("int"), call=dict(declaration=site(8, 11, "other.lite")))
    for start, end, file in [(81, 110, "math.lite"), (93, 109, "other.lite")]:
        r = t.cli(f"type main.lite --span {start}..{end}")["result"]
        fields(r, selected=site(start, end), definition=site(8, 11, file))
    for cmd in ("check", "api"):
        old = t.cli(cmd + " main.lite")
        fields(old, ok=True, diagnostics=[], io=[], requires_gc=False)
        fields(t.cli(cmd + " main.lite" + V2), ok=True, diagnostics=[])


def A23_offline(t):
    t.write("invalid manifest", "lite.toml")
    r = t.cli("explain E1002")["result"]
    fields(r, code="E1002")
    valid, invalid = (r["examples"][k] for k in ("valid", "invalid"))
    require(r["rule"] and r["cost"] and valid and invalid and valid != invalid, "incomplete rule")
    t.text("explain E1002", 0, "E1002", valid, invalid, r["cost"])
    for cmd in ("type main.lite --offset 0", "ownership main.lite --offset 0",
                "explain E1002", "context main.lite --intent fix --diagnostic invalid"):
        t.cli(cmd + " --json-version 1", 2)


def A23_inference(t):
    eq(len(PICK), 130)
    for args, expected in [("b'A', 66", [(99, 103, "byte"), (105, 107, "int")]),
                           ("66, b'A'", [(99, 101, "int"), (103, 107, "byte")])]:
        t.write(PICK.replace("b'A', 66", args))
        j = t.cli("check main.lite" + V2, 1)
        d = one(j["diagnostics"], code="E1002")
        fields(d, type_parameter=site(7, 8), reason="inference_conflict",
               primary=site(*expected[1][:2]))
        require(not d.get("expected_type"), "first inference became a declared target")
        eq([(v["site"], v["type"]) for v in d["inference"]], [(site(a,b), ty) for a,b,ty in expected])
        ref = d["diagnostic_ref"]
        for cmd in ("type main.lite --span 94..108 --why --max-bytes 4096",
                    f"explain main.lite --diagnostic {ref}",
                    f"context main.lite --intent fix --diagnostic {ref} --max-bytes 8192"):
            answer = t.cli(cmd, 1)
            fields(answer, snapshot=j["snapshot"], coverage=dict(complete=False))
            r = answer["result"]
            fields(r, diagnostic=dict(code="E1002", diagnostic_ref=ref, reason="inference_conflict"),
                   call=dict(valid=False, declaration=site(2, 6), site=site(94, 108)))
            fields(one(r["evidence"], rule="type_parameter"), declaration=site(7, 8))
            for index, (a,b,ty) in enumerate(expected):
                fields(one(r["evidence"], rule="argument_inference", index=index),
                       **site(a,b), type=ty, parameter="T")
            if cmd.startswith("type"):
                fields(r, actual=dict(status="blocked"))
            else:
                fields(r, actual=known(expected[1][2]), expected=dict(status="blocked"),
                       behavior_verified=False)
                semantic_fixes("E1002", r["fixes"])
                eq([f["effects"] for f in r["fixes"]], [f["effects"] for f in d["fixes"]],
                   "E1002 explanation vs check")
                # --max-bytes selects the serialized JSON view. Also check the text renderer.
                t.text(cmd.split(" --max-bytes")[0], 1, "E1002", "argument_inference", "byte", "int",
                       *(f"[{a},{b})" for a,b,_ in expected))
        fields(r["contract"], return_type="T")
        fields(one(r["callers"], caller="main.Main"), site=site(94, 98))
        fields(one(r["snippets"], text=f"Pick({args})"), site=site(94, 108))
    t.write("List<T> Empty<T>() { return []; }\nint Main() { let xs: List<int> = Empty(); return 0; }\n")
    d = one(t.cli("check main.lite"+V2, 1)["diagnostics"], code="E1002")
    fields(d, type_parameter=site(14, 15), reason="missing_inference", primary=site(67, 74))


def A23_reordered(t):
    t.write(PICK)
    d = one(t.cli("check main.lite"+V2, 1)["diagnostics"], code="E1002")
    fields(d, id=1)
    cmd = "explain main.lite --diagnostic " + d["diagnostic_ref"]
    one(t.cli(cmd + " --no-gc", 2)["diagnostics"], reason="stale_reference")
    t.write(PICK.replace("4200", "true"))
    j = t.cli("check main.lite"+V2, 1)
    fields(one(j["diagnostics"], id=1), code="E0104")
    new = one(j["diagnostics"], id=2)
    fields(new, code="E1002", primary=site(105, 107))
    one(t.cli(cmd, 2)["diagnostics"], reason="stale_reference")
    t.cli("explain main.lite --diagnostic " + new["diagnostic_ref"], 1)


def A23_back_edge(t):
    eq(len(LOOP), 193)
    t.write(LOOP)
    j = t.cli("ownership main.lite --offset 163", 1)
    d = one(j["diagnostics"], code="E0205")
    fields(d, primary=site(163, 164), reason="use_after_move_on_back_edge")
    fields(one(d["related"], reason="loop_back_edge"), **site(133, 141))
    fields(j["result"], actual=known("ListBuilder<int>"), call=dict(valid=False),
           ownership=dict(status="error", state="possibly_moved", argument_mode="move"))
    steps = ["previous_iteration_move", "loop_back_edge", "current_iteration_use"]
    for r in [j, t.cli("explain main.lite --diagnostic " + d["diagnostic_ref"], 1)]:
        eq([(x["rule"], x["site"]) for x in r["result"]["evidence"] if x["rule"] in steps],
           list(zip(steps, [site(163,164), site(133,141), site(163,164)])))
    t.text("ownership main.lite --offset 163", 1, "E0205", "[163,164)", "[133,141)", *steps)


def A22_borrows(t):
    t.write(control("two-phase"))
    r = t.cli("ownership main.lite --span 64..78")["result"]
    fields(r, call=dict(valid=True, receiver_mode="mut"), ownership=dict(status="known"))
    eq([(v["action"], v["path"]) for v in r["accesses"]
        if v["action"] in ("reserve", "activate", "release") or v["path"] == "b.Count"],
       [("reserve","b"), ("read","b.Count"), ("activate","b"), ("release","b")])
    t.write(PAIR)
    r = t.cli("ownership main.lite --offset 76", 1)["result"]
    fields(r, diagnostic=dict(code="E0204"), call=dict(valid=False), ownership=dict(status="error"))
    fields(one(r["evidence"], rule="conflicting_access", mode="write"),
           path="x", site=site(73, 74), borrow_until=site(64, 78))
    fields(one(r["evidence"], rule="conflicting_access", mode="read"), path="x", site=site(76, 77))


def A24_history(t):
    shutil.copytree(OLD / "selfhost", t.work / "selfhost")
    file = "src/cmd/resolver/main.lite"
    path = t.work / "selfhost" / file
    data = path.read_bytes()
    eq(data.count(b"inputs.Add(arg);"), 1)
    eq(data[328:349], b"ListBuilder<string>()")
    cmd = "--project selfhost/lite.toml --all-targets --no-gc"
    at = f"{cmd} --file {file}"
    before = t.cli(f"type {at} --offset 584 --why --max-bytes 4096")
    fields(before["result"], actual=known("string"), call=dict(valid=True))
    path.write_bytes(data.replace(b"inputs.Add(arg);", b"inputs.Add(true);"))
    j = t.cli(f"type {at} --offset 584 --why --max-bytes 4096", 1)
    t.metrics["type_bytes"] = t.size
    r = j["result"]
    fields(j, coverage=dict(scope="project", targets=["lexer", "parser", "resolver"],
                            complete=False, blocked_total=1,
                            blocked_by_target={"resolver": dict(total=1)},
                            blocked_by_reason={"E0104": dict(total=1)}))
    fields(r, actual=known("bool"), expected=known("string"), selected=site(584, 588, file),
           conversion=dict(status="error", reason="no_implicit_conversion"),
           call=dict(member="ListBuilder<string>.Add", valid=False, site=site(573, 589, file)))
    require(not r.get("converted"), "invalid conversion produced a value")
    fields(one(r["evidence"], rule="initializer"), **site(328,349,file), type="ListBuilder<string>")
    fields(one(r["evidence"], rule="receiver_substitution"), parameter="T", type="string")
    fields(one(r["evidence"], rule="parameter_type"), index=0, type="string")
    d = one(j["diagnostics"], code="E0104")
    fields(d, primary=site(584,588,file), reason="argument_type_mismatch", targets=["resolver"])
    fields(r["diagnostic"], diagnostic_ref=d["diagnostic_ref"])
    ctx = t.cli(f"context {at} --offset 580 --intent inspect --max-bytes 16384" + V2, 1)
    t.metrics["context_bytes"] = t.size
    fields(ctx, snapshot=j["snapshot"], coverage=dict(complete=False), resolution="resolved")
    fields(ctx["result"], use=site(580,583,file),
           symbol=dict(definition=dict(builtin="ListBuilder<string>.Add")))
    ref = d["diagnostic_ref"]
    t.cli(f"explain {cmd.replace('--all-targets','--target resolver')} --diagnostic {ref}", 2)
    fixed = t.cli(f"context {cmd} --intent fix --diagnostic {ref} --max-bytes 8192", 1)
    fields(fixed["result"], diagnostic=dict(diagnostic_ref=ref), actual=known("bool"),
           expected=known("string"), behavior_verified=False)


def storm(count):
    return "int Main() { return 42; }\n" + "".join(
        f"int Bad{i}() {{ return true; }}\n" for i in range(count))


PAGE = "type main.lite --offset 20 --why --max-bytes 4096"


def A24_pages(t):
    n = 96  # Below the separate diagnostic cap.
    raw = storm(n)
    t.write(raw)
    positions = [raw.index(f"Bad{i}()") + len(f"Bad{i}() {{ return ") for i in range(n)]
    errors, gaps, rules, cursors, refs = [], [], [], set(), set()
    offset, suffix = 0, ""
    while True:
        j = t.cli(PAGE + suffix, 1)
        p, c = j["page"], j["coverage"]
        if not offset:
            snapshot = j["snapshot"]
            first = p["next_cursor"]
            total = p["total"]
        fields(j, snapshot=snapshot, diagnostics_total=n, resolution="resolved",
               result=dict(actual=known("int"), selected=site(20,22)))
        fields(c, complete=False, blocked_total=n)
        counts = dict(total=n, returned=len(c["blocked"]), omitted=n-len(c["blocked"]))
        eq(c["blocked_by_reason"], {"E0104": counts}, "reason totals on page")
        eq(c["blocked_by_target"], {MAIN: counts}, "target totals on page")
        fields(p, start=offset, total=total)
        for d in j["diagnostics"]:
            fields(d, code="E0104", reason="return_type_mismatch", actual_type="bool", expected_type="int")
            errors.append(d["primary"])
            refs.add(d["diagnostic_ref"])
        for gap in c["blocked"]:
            fields(gap, reason="E0104", targets=[MAIN])
            gaps.append(gap["location"])
        rules.extend(x["rule"] for x in j["result"].get("evidence", []))
        eq(p["returned"], len(errors)+len(gaps)+len(rules)-offset, "items on page")
        require(0 < p["returned"] <= total-offset, "non-progressing page")
        offset += p["returned"]
        eq(p["truncated"], offset < total)
        if not p["truncated"]:
            require(not p.get("next_cursor"), "cursor past end")
            break
        token = p["next_cursor"]
        require(token and token not in cursors and len(cursors) < 2*n+2, "cursor cycle")
        cursors.add(token)
        suffix = " --cursor " + token
    t.metrics.update(pages=len(cursors)+1, diagnostics=len(errors), blocked=len(gaps))
    eq(rules, ["literal", "return_type"])
    eq(len(refs), n)
    eq(errors, [site(a,a+4) for a in positions], "ordered diagnostics")
    eq(gaps, errors, "coverage details")
    for cmd in (PAGE.replace("20","21"), PAGE.replace("--why", ""), PAGE+" --no-gc"):
        one(t.cli(cmd+" --cursor "+first, 2)["diagnostics"], reason="invalid_cursor")
    t.write(raw.replace("Bad95", "Alt95"))
    one(t.cli(PAGE+" --cursor "+first, 2)["diagnostics"], reason="invalid_cursor")


def A24_budget(t):
    t.write("int Main() { return 42; }\n")
    cmd = "type main.lite --offset 20 --max-bytes "
    err = t.cli(cmd+"1", 2)
    one(err["diagnostics"], reason="budget_too_small")
    needed = err["required_bytes"]
    require(needed > 1, "missing minimum")
    fields(t.cli(cmd+str(needed-1), 2), required_bytes=needed)
    t.cli(cmd+str(needed))
    eq(t.size, needed, "advertised minimum including LF")
    t.write(storm(8) + "int Long() { return " + "Z"*5000 + "; }\n")
    suffix = ""
    for _ in range(16):
        j = t.cli(PAGE+suffix, 1)
        require(j["page"]["returned"] > 0, "empty continuation")
        suffix = " --cursor " + j["page"]["next_cursor"]
        if j["page"]["start"] + j["page"]["returned"] == 10:  # two facts + eight short errors
            break
    err = t.cli(PAGE+suffix, 2)
    one(err["diagnostics"], reason="budget_too_small")
    require(err["required_bytes"] > 4096, "oversize item missing minimum")
    t.metrics.update(minimum=needed, large_item=err["required_bytes"])


def A24_analysis_cap(t):
    t.write(storm(120))
    for cmd in ("check main.lite" + V2, PAGE):
        j = t.cli(cmd, 1)
        fields(j, diagnostics_total=100, coverage=dict(complete=False, blocked_total=101,
               blocked_by_reason=dict(E0104=dict(total=100), diagnostics_truncated=dict(total=1)),
               blocked_by_target={MAIN: dict(total=100)}))
        if cmd == PAGE:
            fields(j, page=dict(truncated=True), result=dict(actual=known("int")))
        else:
            fields(j, page=dict(truncated=False), result=dict(truncated=True))


def A24_conflict_pages(t):
    # One exclusive borrow, one conflicting read, no branches, aliases or second call.
    t.write(PAIR)
    cmd = "ownership main.lite --offset 76"
    full = t.cli(cmd, 1)
    accesses, diagnostics, cursors = [], [], set()
    suffix = ""
    while True:
        j = t.cli(cmd + " --max-bytes 3072" + suffix, 1)
        fields(j, snapshot=full["snapshot"], coverage=dict(complete=False))
        accesses.extend(j["result"].get("accesses", []))
        diagnostics.extend(j["diagnostics"])
        p = j["page"]
        if not p["truncated"]:
            break
        cursor = p["next_cursor"]
        require(p["returned"] > 0 and cursor not in cursors and len(cursors) < 32, "no progress")
        cursors.add(cursor)
        suffix = " --cursor " + cursor
    require(cursors, "missing continuation exercise")
    eq(accesses, full["result"]["accesses"], "access order across pages")
    fields(one(diagnostics, code="E0204"), primary=site(76, 77))
    conflicts = [x for x in accesses if x["action"] == "conflict"]
    t.metrics.update(pages=len(cursors)+1, conflicts=len(conflicts))
    for row in conflicts:
        fields(row, path="x", definition=site(57, 58), site=site(76, 77), related=site(73, 74))
    eq(len(conflicts), 1, "Pair(mut x, x) conflict [76,77) with [73,74)")
