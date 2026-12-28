"""Independent source mutations and hand-written behavior expectations, never AI replies."""
from packets import TASKS, load, prepare, require, write
from .oracle import broken, budget, candidate, race, verify_budget

INT = {"call": "Pick<int>(b'A', 66)"}
BYTE = {"call": "Pick(b'A', b'B')"}
LOOP = {"dispatch": "Take(move batch, n);\n        batch = ListBuilder<int>();\n        batch.Add(tag);"}
STATS = {"mode": "borrow mut fn",
         "callback": """[limit, mut calls] (x) => {
        calls += 1;
        if (x < 0) { throw Fault.Stop; }
        return x >= limit;
    }"""}
CHAIN = {
    "contract": "mut void Report(Diagnostic diagnostic, int cap) throws Fault;",
    "counter": """pub mut void Report(Diagnostic diagnostic, int cap) throws Fault {
        if (this.Count >= cap) { throw Fault.Full; }
        this.Count += 1;
    }""",
    "builder": """pub mut void Report(Diagnostic diag, int cap) throws Fault {
        if (this.Errors.Count >= cap) { throw Fault.Full; }
        this.Errors.Add(diag.Offset);
    }""",
    "all": "void ReportAll<borrow S>(mut S sink, ListView<Diagnostic> items, int cap) throws Fault",
    "report": "sink.Report(item, cap)?;",
    "parse": "void Parse<borrow S>(mut S sink, List<Diagnostic> items, int cap) throws Fault",
    "forward": "ReportAll(mut sink, items[..], cap)?;",
    "run": """match (Parse(mut counter, ds, cap)) {
        Ok => { print("ok"); }
        Err(_) => { print("full"); }
    }
    match (Parse(mut builder, ds, cap)) {
        Ok => { print("ok"); }
        Err(_) => { print("full"); }
    }"""
}
REUSE = {"first": "b.ToList()", "reset": "b.Clear();"}
TRANSFER = {"second": "List<byte>.From(move b)"}
CASES = [
    ("pick", INT, None),
    ("pick", BYTE, "value cannot hold 300"),
    ("undecided", BYTE, None),
    ("loop", LOOP, None),
    ("loop", {"dispatch": "Take(move batch, n); break;"}, "stdout"),
    ("closure", STATS, None),
    ("closure", dict(STATS, callback=STATS["callback"].replace("x >=", "x >")), "stdout"),
    ("closure", dict(STATS, callback=STATS["callback"].replace("calls += 1;", "if (x >= 0) { calls += 1; }")),
     "stdout"),
    ("interface", CHAIN, None),
    ("interface", dict(CHAIN, builder=CHAIN["builder"].replace("this.Errors.Add(diag.Offset);", "")), "stdout"),
    ("interface", dict(CHAIN, report="match (sink.Report(item, cap)) { Ok => {} Err(_) => {} }"), "stdout"),
    ("budget", {"argument": "arg"}, None),
    ("budget", {"argument": '"main.lite"'}, "stdout"),
    ("reuse", REUSE, None),
    ("reuse", TRANSFER, "first buffer not reused"),
    ("transfer", TRANSFER, None),
    ("transfer", REUSE, "payload copied"),
]


def controls(lite, root, compiler):
    report = dict(mode="controls", compiler=compiler, cases=[])
    print(root, flush=True)
    for i, (key, edits, reject) in enumerate(CASES):
        name = f"{i:02d}-{key}"
        row = dict(name=name, expected_rejection=reject, edits=edits)
        report["cases"].append(row)
        try:
            candidate(lite, root / name, key, edits, row)
        except (ValueError, KeyError, IndexError) as error:
            row["difference"] = str(error)
        ok = ("difference" not in row if reject is None else row.get("difference", "").startswith(reject))
        row["passed"] = ok
        print(name, "OK" if ok else row.get("difference", "unexpected acceptance"), flush=True)
        write(root / name / "control.json", row)
    for key in ("broken", "race", "budget"):
        folder = root / key
        prepare(lite, folder, key, "plus")
        record = load(folder / "record.json")
        row = report[key] = {}
        if key == "budget":
            row["starts"] = budget(record)
            row["fresh"] = verify_budget(lite, folder / "test", record)
        else:
            (broken if key == "broken" else race)(lite, folder / "test", record, row)
        print(key, "OK", flush=True)
    from ask import digest
    report["compiler_unchanged"] = digest(lite.read_bytes()) == compiler["sha256"]
    report["passed"] = report["compiler_unchanged"] and all(row["passed"] for row in report["cases"])
    write(root / "report.json", report)
    require(report["passed"], "control failures, see report.json")
