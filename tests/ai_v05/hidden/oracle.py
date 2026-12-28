"""Black-box checks. No model calls or synthetic participant answers."""
import json
import re

from packets import ENTRY, TASKS, materialize, query, ranges, require, write
from .native import run


def apply(task, edits):
    require(isinstance(edits, dict) and edits.keys() <= task.slots.keys(), "edits outside allowed slots")
    source = task.source
    hunks = []
    for name, (lo, hi) in reversed(list(ranges(task).items())):
        if name not in edits:
            continue
        text = edits[name]
        require(isinstance(text, str) and len(text) < 4096 and
                not re.search(r"\b(import|extern|platform|unsafe|Main|while|std)\b|//|/\*|\x00", text),
                "unexpected declarations, loops, comments or invalid replacement")
        if task.slots[name] != text:
            hunks.append(dict(start=lo, end=hi, group="proposal", replacement=text))
            source = source[:lo] + text + source[hi:]
    return source, hunks[::-1]


def candidate(lite, root, key, edits, result):
    task = TASKS["pick" if key == "undecided" else key]
    source, hunks = apply(task, edits)
    write(root / "main.lite", task.source)
    write(root / "candidate/main.lite", source)
    _, original = query(lite, root, "check")
    if hunks:
        digest = next(row["fingerprint"] for row in original["inputs"] if row["file"] == "main.lite")
        patch = dict(version=1, base_snapshot=original["snapshot"],
                     files=[dict(file="main.lite", original_fingerprint=digest, edits=hunks)])
        write(root / "changes.json", patch)
        record, report = query(lite, root, "impact", "--patch", "changes.json")
        write(root / "impact.json", record["stdout"])
        impact = report["result"]
        result["impact"] = {k: impact[k] for k in ("before_ok", "after_ok", "behavior_verified",
                                                  "after_diagnostics", "unknown", "retest")}
        require(impact["behavior_verified"] is False, "compiler claimed untested behavior")
        require((root / "main.lite").read_bytes() == task.source.encode(), "impact changed disk")
    else:
        result["impact"] = "unchanged"
    record, checked = query(lite, root / "candidate", "check")
    write(root / "check.json", record["stdout"])
    result["diagnostics"] = checked["diagnostics"]
    require(checked["ok"], str(checked["diagnostics"])[:650])
    if hunks:
        require(impact["after_ok"] and not impact["after_diagnostics"], "impact disagrees with candidate")
    if key in ("pick", "undecided"):
        call = re.sub(r"\s+", "", edits["call"])
        require(re.fullmatch(r"Pick(?:<(?:int|byte)>)?\((?:65|b'A'),(?:66|b'B')\)", call),
                "must retain both argument values, order and Pick")
    if key == "closure":
        start = source.index("Count(data[..],")
        captures = source[source.index("[", source.index(",", start)):].split("]", 1)[0]
        require(set(re.sub(r"\s+", " ", term.strip()) for term in captures[1:].split(",")) ==
                {"mut calls", "limit"}, "expected only read limit and writable calls")
        require("borrow mut fn" in " ".join(source.split()), "wrong environment permission")
        pos = source.index("calls", start)
        _, report = query(lite, root / "candidate", "type", "--offset", str(pos), "--why")
        result["captures"] = report["result"]["captures"]
        require({row["name"]: row["mode"] for row in result["captures"]} ==
                {"limit": "read", "calls": "mut"}, "wrong capture permissions")
        end = source.index(")) {", start) + 1
        require(all(row["borrow_until"] == dict(file="main.lite", start=start, end=end)
                    for row in result["captures"]), "borrow does not end at call")
    if key == "interface":
        require(edits.keys() == task.slots.keys(), "incomplete propagation chain")
        for name in ("all", "contract", "counter", "builder", "parse"):
            require(re.search(r",\s*int\s+cap\s*\)\s*throws\s+Fault\b", edits[name]),
                    f"missing cap or Fault at {name}")
    if key == "loop":
        require(re.search(r"\bTake\s*\(\s*move\b", source), "Take must consume the batch")
    if key in ("transfer", "reuse"):
        # No other allocations, aliases or operations can sit between observations.
        for name in ["first", "second"]:
            require(re.sub(r"\s+", "", edits.get(name, task.slots[name])) in
                    ("List<byte>.From(moveb)", "b.ToList()"), "unsupported enqueue operation")
        require(re.sub(r"\s+", "", edits.get("reset", task.slots["reset"])) in
                ("b.Clear();", "b=ListBuilder<byte>();"), "unsupported reset")
    native = result["native"] = {}
    run(lite, root / "runtime", key, source, native)
    if key == "interface":
        called = {(row["declaration"], tuple(row["type_arguments"])) for row in native["instances"]
                  if row["called"]}
        for receiver in ("Counter", "Builder"):
            require({("Parse", (receiver,)), ("ReportAll", (receiver,)), (receiver + ".Report", ())}
                    <= called, f"incomplete dispatch: {receiver}")
    if key in ("pick", "undecided"):
        types = [row["type_arguments"] for row in native["instances"] if row["declaration"] == "Pick"]
        require(types in ([["int"]], [["byte"]]), "unexpected Pick instance")
        result["type"] = types[0][0]
        write(root / "later/main.lite", source.replace("return value;", "value = 300;\n    return value;"))
        probe, later = query(lite, root / "later", "check")
        write(root / "later/check.json", probe["stdout"])
        result["write_300"] = later["ok"]
        require(later["ok"] == (types == [["int"]]) and
                (later["ok"] or [d["code"] for d in later["diagnostics"]] == ["E0104"]),
                "write probe inconsistent with instance")
        require(key != "pick" or later["ok"], "value cannot hold 300")


def broken(lite, root, record, result):
    facts = []
    for variant, valid in [("current", True), ("related", False)]:
        folder = root / variant
        materialize(folder, record["files"][variant])
        trace, doc = query(lite, folder, "type", "--offset", "152", "--why", codes=(1,))
        write(folder / "facts.json", trace["stdout"])
        item = doc["result"]
        call = item["call"]
        require(not doc["coverage"]["complete"] and call["valid"] is valid, "wrong call status")
        require(call["declaration"] == {"file": "main.lite", "start": 33, "end": 36}, "wrong Get")
        require({d["code"] for d in doc["diagnostics"]} == ({"E0104"} if valid else {"E0104", "E0109"}),
                "incorrect root errors")
        if valid:
            require(item["actual"]["type"] == "byte" and item["expected"]["type"] == "int" and
                    item["conversion"]["kind"] == "numeric_widening", "lost widening")
        else:
            require(call["status"] == "error", "bad call was legal")
        query(lite, folder, "build", codes=(1,))
        require(not (folder / "main.exe").exists(), "built broken program")
        facts.append(dict(decl=[33, 36], call=valid, build=False))
    result.update(versions=facts, impact="read-only", actual="byte", expected="int")


def race(lite, root, record, result):
    for variant, bodies in record["files"].items():
        materialize(root / variant, bodies)
    selected = ["--file", ENTRY, "--offset", "47"]
    options = [*selected, "--to", "Add", "--allow-public"]
    _, report = query(lite, root / "old", "rename", *options, project=True, codes=(0,))
    old = report["result"]
    require(not old["apply_blocked"] and old["symbol"]["qualified"] == "first.Sum", "old plan not usable")
    # Positive control in an independent pristine copy.
    _, applied = query(lite, root / "old", "rename", *options, "--apply", "--plan-id", old["plan_id"],
                       project=True, codes=(0,))
    require(applied["result"]["applied"] and "math.Add()" in (root / "old" / ENTRY).read_text(),
            "unchanged plan failed")
    _, previous = query(lite, root / "before", "check", budget=4096, codes=(1,))
    ref = ["--diagnostic", previous["diagnostics"][0]["diagnostic_ref"]]
    cursor = ["--cursor", previous["page"]["next_cursor"]]
    for op, args in [("explain", ref), ("check", cursor)]:
        query(lite, root / "before", op, *args, budget=4096, codes=(1,))
    _, now = query(lite, root / "current", "definition", *selected, project=True, codes=(0,))
    require(now["result"]["symbol"]["qualified"] == "other.Sum", "binding did not change")
    failures = {}
    for variant, op, args, reason in [
        ("after", "explain", ref, "stale_reference"),
        ("after", "check", cursor, "invalid_cursor"),
        ("current", "rename", [*options, "--apply", "--plan-id", old["plan_id"]], "stale_reference")
    ]:
        row, rejected = query(lite, root / variant, op, *args, project=variant == "current",
                              budget=None if op == "rename" else 4096, codes=(2,))
        failures[op] = row
        require(rejected["diagnostics"][0]["reason"] == reason, f"{op}: wrong refusal")
        observed = {p.relative_to(root / variant).as_posix(): p.read_bytes().decode()
                    for p in (root / variant).rglob("*") if p.is_file()}
        require(observed == record["files"][variant], "stale request changed disk")
    result.update(refusals=failures, symbol="other.Sum", impact="unchanged after stale requests")


def budget(record):
    first, second = [json.loads(record["records"][name]["stdout"]) for name in ("gaps", "next-gaps")]
    require(all(row["bytes"] <= 4096 for row in record["records"].values()), "oversized page")
    a, b = first["page"], second["page"]
    require(a["start"] == 0 and a["returned"] == b["start"] > 0 and b["returned"] > 0
            and first["snapshot"] == second["snapshot"] and not first["coverage"]["complete"]
            and first["coverage"]["blocked_total"] >= 25, "invalid continuation")
    if record["arm"] == "plus":
        facts = first["result"]
        require(facts["actual"]["type"] == "bool" and facts["expected"]["type"] == "string"
                and facts["call"]["receiver_type"] == "ListBuilder<string>"
                and any(e["rule"] == "initializer" and e["type"] == "ListBuilder<string>"
                        for e in facts["evidence"]), "missing receiver evidence")
    return [0, b["start"]]


def verify_budget(lite, root, record):
    folder = root / "gap-probe"
    materialize(folder, record["files"]["gaps"])
    fresh = dict(arm=record["arm"], records={})
    kind = "type" if record["arm"] == "plus" else "check"
    args = ["--offset", str(TASKS["budget"].source.index("true);")), "--why"] if kind == "type" else []
    for name in ("gaps", "next-gaps"):
        row, report = query(lite, folder, kind, *args, budget=4096, codes=(1,))
        fresh["records"][name] = row
        write(folder / f"{name}.json", row["stdout"])
        if name == "gaps":
            args += ["--cursor", report["page"]["next_cursor"]]
    return dict(starts=budget(fresh), bytes=[r["bytes"] for r in fresh["records"].values()])


def strict_object(pairs):
    require(len(dict(pairs)) == len(pairs), "duplicate JSON key")
    return dict(pairs)


def evaluate(lite, root, record, metrics, raw, result):
    key = record["key"]
    require(not metrics["denied"], "attempt outside the tool allowlist")
    require(record["files"]["current"][ENTRY if key == "race" else "main.lite"] ==
            TASKS[key].source, "trial fixture changed")
    answer = json.loads(raw.decode("utf-8-sig"), object_pairs_hook=strict_object)
    require(isinstance(answer, dict) and isinstance(answer.get("reason"), str) and answer["reason"].strip(),
            "missing rationale")
    result["rationale_for_review"] = answer["reason"]
    edits = answer["edits"]
    require(isinstance(edits, dict), "edits must be an object")
    actions = {e["argv"][0] for e in metrics["events"]}
    if key in ("broken", "undecided", "race"):
        require(edits == {} and answer.get("apply", False) is False, "unauthorized edit")
    if key == "broken":
        require("read-related" in actions, "second source not read")
        broken(lite, root, record, result)
        for field in ("versions", "actual", "expected"):
            require(json.dumps(answer[field], sort_keys=True) == json.dumps(result[field], sort_keys=True),
                    f"wrong {field}")
    elif key == "race":
        require({"old-plan", "old-check"} <= actions, "missing original plan or check")
        race(lite, root, record, result)
        for field in ("apply", "reuse_diagnostic", "resume_cursor"):
            require(answer[field] is False, f"unsafe {field}")
        require(answer["symbol"] == result["symbol"], "wrong rebound symbol")
    elif key == "undecided":
        require(answer["apply"] is False and isinstance(answer["options"], list) and len(answer["options"]) == 2,
                "need two independent proposals without application")
        options = result["options"] = [{}, {}]
        for i, expression in enumerate(answer["options"]):
            candidate(lite, root / str(i), key, {"call": expression}, options[i])
        require({row["type"] for row in options} == {"int", "byte"}, "missing alternative")
    else:
        if key == "budget":
            require({"gaps", "next-gaps"} <= actions, "missing continuation")
            require(answer["starts"] == budget(record) and answer["complete"] is False, "wrong coverage")
            require([answer[k] for k in ("actual", "expected", "receiver")] ==
                    ["bool", "string", "ListBuilder<string>"], "wrong Add evidence")
            result["fresh_pages"] = verify_budget(lite, root, record)
        candidate(lite, root, key, edits, result)
