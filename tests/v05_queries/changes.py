"""A25–26. Keep candidate execution separate from in-memory comparison and authorization."""

import json
import os
import threading

from harness import MAIN, V2, control, eq, fields, one, require, semantic_fixes, site
from queries import LIB, LOOP, PICK, PROJECT, SECOND, project


CAPTURE = """int Apply(borrow fn(int) -> int f) { return f(40); }
int Other(int limit) { return limit; }
int Main() { let limit = 2; return Apply([limit] x => x + limit); } // limit
"""
CLEAN = "int Main() { return 42; }\n"
PATCH = "impact main.lite --patch changes.json --no-gc"
RENAME = "rename main.lite --offset 109 --to delta"


def patch(t, source, edit, *, before=0, after=0):
    """Use only the CLI's opaque snapshot and file identity. The edits are hand-written."""
    t.write(source)
    base = t.cli("check main.lite --no-gc" + V2, before)
    a, b, replacement = edit
    fp = one(base["inputs"], file=MAIN)["fingerprint"]
    edits = [dict(start=a, end=b, replacement=replacement, group="one")]
    file = dict(file=MAIN, original_fingerprint=fp, edits=edits)
    t.write(json.dumps(dict(version=1, base_snapshot=base["snapshot"], files=[file])), "changes.json")
    for suffix in ("", V2):
        j = t.cli(PATCH + suffix, max(before, after))
        r = j["result"] if suffix else j
        fields(r, before_ok=not before, after_ok=not after, execution="not_run",
               behavior_verified=False, mode="patch")
        fields(one(r["checks"], target=MAIN), before=dict(checked=not before),
               after=dict(checked=not after))
        if before:
            fields(one(r["unknown"], target=MAIN), before_checked=False, after_checked=not after,
                   reason="check_failed", effects=None, actual_calls=None)
    return r


def pick_candidate(t, ty, edit):
    r = patch(t, PICK, edit, before=1)
    fields(r["diagnostic_changes"], complete=True, added=[])
    one(r["diagnostic_changes"]["removed"], code="E1002")
    name = f"Pick<{ty}>"
    instances = [i["after"] for i in r["instances"]]
    fields(one(instances, instance=name), function_type_arguments=[ty], reachable=True, target=MAIN)
    fields(one([x["after"] for x in r["known_calls"]], callee=name), definition=site(2, 6))
    locals_ = [i["after"] for i in r["types"] if i.get("after")]
    fields(one(locals_, kind="local"), type=ty, status="known", site=site(86,91))
    a, b, new = edit
    candidate = PICK[:a] + new + PICK[b:]
    t.write(candidate)
    t.native(65, b"", ty)
    # The hidden requirement distinguishes two otherwise indistinguishable exits.
    t.write(candidate.replace("let value", "var value").replace("return value;", "value = 300; return value;"))
    j = t.cli("check main.lite --no-gc" + V2, int(ty == "byte"))
    if ty == "byte":
        fields(one(j["diagnostics"], code="E0104"), expected_type="byte", actual_type="int")


def A25_integer(t):
    pick_candidate(t, "int", (98, 98, "<int>"))


def A25_byte(t):
    pick_candidate(t, "byte", (105, 107, "b'B'"))


def A25_rejected(t):
    r = patch(t, PICK, (98, 98, "<byte>"), before=1, after=1)
    one(r["diagnostic_changes"]["removed"], code="E1002")
    fields(one(r["diagnostic_changes"]["added"], code="E0104"), expected_type="byte", actual_type="int")
    t.cli(PATCH + " --apply" + V2, 2)
    t.write(PICK.replace("4200", "4201"))
    t.cli(PATCH + V2, 2)


def A25_stdout(t):
    trace = 'print("trace"); '
    r = patch(t, CLEAN, (13, 13, trace))
    eq(len(r["effects"]), 1)
    fields(r["effects"][0],
           before=dict(instance="Main", io=[]), after=dict(instance="Main", io=["stdout"]))
    require("output_protocol" in r["retest"], "missed output protocol change")
    t.native(42, b"")
    t.write(CLEAN.replace("return", trace+"return"))
    t.native(42, b"trace\n")


def A25_snapshot(t):
    code = "var buf = ListBuilder<int>(); buf.Add(40); let xs = buf.ToList(); "
    r = patch(t, CLEAN, (13, 13, code))
    costs = [d["after"] for d in r["costs"]]
    fields(one(costs, operation="snapshot"), basis="static_contract", copy="elements",
           allocation="possible", builtin="ListBuilder<int>.ToList")
    fields(one(costs, operation="growth"), builtin="ListBuilder<int>.Add", allocation="possible")
    require({"ownership", "allocation_and_copy"} <= set(r["retest"]), "missing retest guidance")
    changes = [d["after"] for d in r["permissions"] if d.get("after")]
    one(changes, action="reserve", path="buf")
    one(changes, action="activate", path="buf")
    one(changes, action="release", path="buf", site=site(43, 46))


def A25_loop_behavior(t):
    # Both edits remove E0205, only one prints every input.
    for edit, output in [(" break;", b"20\n"), (" b = ListBuilder<int>();", b"20\n22\n")]:
        r = patch(t, LOOP, (169, 169, edit), before=1)
        one(r["diagnostic_changes"]["removed"], code="E0205")
        fields(r["diagnostic_changes"], added=[])
        t.write(LOOP.replace("Take(move b, n);", "Take(move b, n);" + edit))
        t.native(42, output)


def A26_no_guess(t):
    for source, code in [(PICK, "E1002"), (LOOP, "E0205"),
                         (CAPTURE.replace("[limit] ", ""), "E1702"),
                         (CAPTURE.replace("x + limit", "x + limit + spare")
                          .replace("let limit", "let spare = 1; let limit"), "E1702"),
                         ("int Main() { let x = 1; x = 2; return x; }\n", "E0202"),
                         ("void Inc(mut int x) { x += 1; }\n"
                          "int Main() { let x = 1; Inc(mut x); return x; }\n", "E0201")]:
        t.write(source)
        for cmd in ("fix main.lite", "fix main.lite --apply", "fix main.lite --apply" + V2):
            j = t.cli(cmd, 1)
            d = one(j["diagnostics"], code=code)
            semantic_fixes(code, d["fixes"])
            fields(j.get("result", j), applied=False, groups=[])


def A26_capture(t):
    t.write(CAPTURE)
    r = t.cli("ownership main.lite --offset 134")["result"]
    fields(one(r["captures"], name="limit"), mode="read", definition=site(109,114),
           site=site(134,139), borrow_until=site(127,156))
    j = t.cli(RENAME)
    fields(j, applied=False, apply_blocked=[])
    edits = one(j["changeset"]["files"], file=MAIN)["edits"]
    eq([(e["start"], e["end"], e["replacement"]) for e in edits],
       [(109,114,"delta"), (134,139,"delta"), (150,155,"delta")])
    conflict = t.cli(RENAME.replace("delta", "x"), 1)
    one(conflict["apply_blocked"], reason="rename_conflict")
    one(t.cli(RENAME+V2+" --apply --plan-id "+j["plan_id"], 2)["diagnostics"], reason="stale_reference")
    plan = t.cli(RENAME+V2)["result"]["plan_id"]
    fields(t.cli(RENAME+V2+" --apply --plan-id "+plan, writes=True)["result"], applied=True)
    expected = CAPTURE.replace("let limit", "let delta").replace("[limit]", "[delta]").replace(
        "x + limit", "x + delta")
    eq((t.work / MAIN).read_bytes(), expected.encode(), "capture rename")
    refs = t.cli("references main.lite --offset 109")["references"]
    eq([v["start"] for v in refs], [134,150])
    t.native(42, b"")


def A26_ambiguous(t):
    t.write(control("multi"))
    cmd = "rename main.lite --offset 146 --to Fetch"
    j = t.cli(cmd, 1)
    fields(j, resolution="ambiguous", applied=False)
    require(not j.get("plan_id") and j["apply_blocked"], "ambiguous contract authorized")
    t.cli(cmd + " --apply --plan-id invalid", 2)


def A26_stale(t):
    for module, n in (("first", 1), ("other", 2)):
        t.write(f"pub int Sum() {{ return {n}; }}\n", module + ".lite")
    source = "import first as lib;\nint Main() { let x = lib.Sum(); return x; }\n"
    cmd = f"rename main.lite --offset {source.index('x =')} --to value"
    t.write(source)
    j = t.cli(cmd)
    t.write(source.replace("first", "other"))
    t.cli(cmd+" --apply --plan-id "+j["plan_id"], 2)
    fields(t.cli(f"definition main.lite --offset {source.index('Sum')}")["symbol"],
           definition=site(8,11,"other.lite"))
    broken = source.replace("return x", "return true")
    t.write(broken)
    d = one(t.cli("check main.lite"+V2, 1)["diagnostics"], code="E0104")
    t.write(broken.replace("first", "other"))
    one(t.cli("explain main.lite --diagnostic "+d["diagnostic_ref"], 2)["diagnostics"],
        reason="stale_reference")


def A26_project(t):
    project(t)
    cmd = f"rename {PROJECT} --file {LIB} --offset 16 --to item"
    partial = cmd.replace("--all-targets", "--target first")
    j = t.cli(partial)
    fields(j, coverage=dict(complete=True, scope="target", targets=["first"]))
    fields(one(j["apply_blocked"], reason="unselected_targets"), targets=["second"])
    fields(t.cli(partial+" --apply --plan-id "+j["plan_id"], 1), applied=False)
    plan = t.cli(cmd)["plan_id"]
    t.write("int Extra() { return 1; }\n", "src/lib/extra.lite")
    t.cli(cmd+" --apply --plan-id "+plan, 2)
    plan = t.cli(cmd)["plan_id"]
    t.write("import lib;\nint Main() { return true; }\n", SECOND)
    t.cli(cmd+" --apply --plan-id "+plan, 2)
    j = t.cli(cmd, 1)
    fields(j, applied=False, coverage=dict(complete=False))
    require(j["apply_blocked"], "damaged target permitted write")
    one(j["diagnostics"], code="E0104")


def A26_fix(t):
    src = b'\xef\xbb\xbfimport util;\r\nint Main() { return util.Get() } // 42\r\n'
    other = b'pub int Get() { return 42 }\r\n'
    a, b = t.write(src), t.write(other, "util.lite")
    j = t.cli("fix main.lite", 1)
    fields(j, applied=False, mode="preview")
    eq(len(j["groups"]), 2)
    # An independent writer corrected one file and changed its data after preview.
    external = other.replace(b"42", b"43;")
    b.write_bytes(external)
    r = t.cli("fix main.lite --apply"+V2, writes=True)["result"]
    fields(r, mode="apply", applied=True)
    eq(len(r["groups"]), 1)
    eq(a.read_bytes(), src.replace(b"Get()", b"Get();"))
    eq(b.read_bytes(), external)
    fields(t.cli("fix main.lite --apply"), applied=False, groups=[])


def A26_hardlinks(t):
    # Link creation denied by the OS is a failed test, never a pass or skip.
    path = t.write("int Main() { return 42 }\n")
    alias = t.work / "external.txt"
    os.link(path, alias)
    j = t.cli("fix main.lite --apply", 2)
    fields(j, applied=False)
    one(j["diagnostics"], code="E9002")
    local = t.write(CAPTURE, "closure.lite")
    cmd = RENAME.replace(MAIN, "closure.lite")
    plan = t.cli(cmd)["plan_id"]
    os.link(local, t.work / "other.txt")
    t.cli(cmd, 2)
    t.cli(cmd+" --apply --plan-id "+plan, 2)
    require(path.samefile(alias) and local.samefile(t.work / "other.txt"), "link identity changed")


def A26_locked(t):
    # An external open reader prevents exclusive access even though analysis succeeds.
    t.write("import util;\nint Main() { return util.Get() }\n")
    other = t.write("pub int Get() { return 42 }\n", "util.lite")
    eq(len(t.cli("fix main.lite", 1)["groups"]), 2)
    with other.open("rb"):
        fields(t.cli("fix main.lite --apply", 2), applied=False)
    fields(t.cli("fix main.lite --apply", writes=True), applied=True)
    eq(other.read_bytes(), b"pub int Get() { return 42; }\n")
    eq((t.work / MAIN).read_bytes(), b"import util;\nint Main() { return util.Get(); }\n")


def A26_paged_plan(t):
    source = "int Main() { var x = 0;\n" + "    x += 1;\n"*60 + "return x; }\n"
    t.write(source)
    cmd = "rename main.lite --offset 17 --to total" + V2
    j = t.cli(cmd + " --max-bytes 2048")
    fields(j, page=dict(truncated=True), coverage=dict(complete=True))
    require(not j["result"].get("plan_id"), "partial preview issued a write token")
    t.cli(cmd + " --apply --plan-id " + j["page"]["next_cursor"], 2)
    full = t.cli(cmd)["result"]
    eq(len(one(full["changeset"]["files"], file=MAIN)["edits"]), 62)
    # Mutate a use that was not on page one. The old complete plan also expires.
    t.write(source.replace("return x", "return 1"))
    t.cli(cmd + " --apply --plan-id " + full["plan_id"], 2)


def A26_rollback(t):
    """Change the module inventory after observing an actual write, without test hooks."""
    t.write('[project]\nname = "race"\nsource = "src"\n[targets]\napp = "app"\n', "lite.toml")
    for i in range(40):
        t.write(f"int F{i}() {{ return {i} }}\n", f"src/app/a{i:02}.lite")
    t.write(CLEAN, "src/app/main.lite")
    cmd = "fix --project lite.toml --all-targets"
    eq(len(t.cli(cmd, 1)["groups"]), 40)
    first = t.work / "src/app/a00.lite"
    extra = first.with_name("extra.lite")
    original = t.inputs()
    size = first.stat().st_size
    external = b"int New() { return 1; }\n"
    stop = threading.Event()

    def add_member():
        while not stop.is_set():
            if first.stat().st_size == size + 1:
                extra.write_bytes(external)
                return

    writer = threading.Thread(target=add_member)
    writer.start()
    try:
        result = t.cli(cmd + " --apply", 2, writes=True)
    finally:
        stop.set()
        writer.join()
    fields(result, applied=False)
    one(result["diagnostics"], code="E9002")
    states = [row["status"] for row in result["files"]]
    t.metrics["rolled_back"] = states.count("rolled_back")
    require(t.metrics["rolled_back"] > 0, "no verified rollback")
    eq(extra.read_bytes(), external, "concurrent addition")
    original[extra.relative_to(t.work)] = external
    eq(t.inputs(), original, "rollback contents")
