"""Independent projection tests. Run with python -I tools/v07/qt/test.py <exe>."""
import json
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[3]
EXE = Path(sys.argv[1]).resolve(strict=True)
base = ROOT / "target/v07/QT/test"
base.mkdir(parents=True, exist_ok=True)
run = Path(tempfile.mkdtemp(dir=base))
print(run, flush=True)
shutil.copyfile(ROOT / "examples/batch.lite", run / "batch.lite")
errors = []


def write(name, content):
    (run / name).write_bytes(content.encode("utf-8"))
    return name


def test(ok, case):
    if not ok:
        print("FAILED", case)
        errors.append(case)


def invoke(label, args, status=0, exe=EXE):
    cmd = [str(exe), *args, "--json"]
    write(label + ".argv", json.dumps(cmd, ensure_ascii=False))
    p = subprocess.run(cmd, cwd=run, capture_output=True, timeout=90)
    (run / (label + ".json")).write_bytes(p.stdout)
    (run / (label + ".err")).write_bytes(p.stderr)
    write(label + ".status", str(p.returncode))
    test(p.returncode == status and not p.stderr, label + " exit")
    try:
        return json.loads(p.stdout)
    except ValueError:
        test(False, label + " JSON")
        return {}


def result(label, args, status=0):
    return invoke(label, args.split(), status).get("result", {})


def rules(value, rule):
    return [x for x in value.get("evidence", []) if x["rule"] == rule]


def start(text, part):
    return text.encode().index(part.encode())


def typed(label, src, part, status=0, kind="type"):
    name = write(label + ".lite", src)
    args = f"{kind} {name} --offset {start(src, part)}"
    if kind == "type":
        args += " --why"
    return result(label, args, status)


def payload(value):
    if "result" in value:
        return value["result"]
    envelope = {"snapshot", "inputs", "coverage", "page", "diagnostics", "version", "query"}
    return {key: item for key, item in value.items() if key not in envelope}


samples = {}
for label, args in [
    ("call", "type batch.lite --span 596..648 --why"),
    ("captured", "type batch.lite --offset 623 --why"),
    ("contract", "type batch.lite --offset 409 --why"),
    ("permission", "ownership batch.lite --offset 615"),
    ("inspect", "context batch.lite --offset 603 --json-version 2"),
    ("rename", "context batch.lite --offset 518 --intent rename"),
]:
    sample = payload(invoke(label, args.split()))
    samples[label] = sample
    if len(sys.argv) > 2:
        old = invoke(label + ".oracle", args.split(), exe=Path(sys.argv[2]).resolve(strict=True))
        test(sample == payload(old), label + " legacy result")

test(samples["call"]["call"]["method_type_arguments"] == ["Total"] and
     samples["call"]["call"]["owner_type_arguments"] == ["int"] and
     samples["call"]["dispatches"][0]["implementation"]["definition"]["start"] == 120 and
     samples["call"]["captures"][0]["site"]["start"] == 623, "dispatch and capture")
test(samples["permission"]["ownership"]["mutable_binding"] and
     samples["permission"]["ownership"]["argument_mode"] == "mut", "write permission")

src = 'int Id(int x){return x;} int Main(){let text="中文";return Id(Id(1) // + 2\n + 3);}'
for label, part, role in (("operator", "+ 3", "operator"), ("operand", "1)", "argument"),
                          ("literal", "中", "initializer")):
    x = typed(label, src, part)
    test(x.get("selected", {}).get("role") == role, label)
for label, part in (("space", " + 3"), ("comment", "+ 2")):
    x = typed(label, src, part, 1)
    test(x.get("resolution") == "missing", label)
result("boundary", f"type literal.lite --offset {start(src, '中')+1}", 2)
result("partial", f"type literal.lite --span {start(src, 'Id(1)')}..{start(src, 'Id(1)')+4}", 1)

box = "type Box<T> {\n    T Value;\n    T Get() { return this.Value; }\n}\nint Other() { return true; }\nint Main() {\n    let box = Box<byte>(b'*');\n    return box.Get();\n}\n"
x = typed("box", box, "Get();", 1)
test(x.get("actual", {}).get("type") == "byte" and x["expected"]["type"] == "int" and
     x["conversion"]["kind"] == "numeric_widening" and "diagnostic" not in x, "partial failure")
y = typed("receiver", box.replace("Box<byte>(b'*')", "42             "), "Get();", 1)
test("definition" not in y and not y.get("call", {}).get("valid"), "missing member")

bad = 'int Main(){var inputs=ListBuilder<string>();inputs.Add(true);return 0;}'
x = typed("builtin", bad, "true", 1)
test(x.get("actual", {}).get("type") == "bool" and x.get("expected", {}).get("type") == "string"
     and x.get("conversion", {}).get("reason") == "no_implicit_conversion" and
     x.get("call", {}).get("member") == "ListBuilder<string>.Add" and
     all(rules(x, key) for key in ("initializer", "receiver_substitution", "parameter_type")),
     "builtin mismatch")

pick = "T Pick<T>(T a, T b) { return a; }\n\nint Other() { return 4200; }\n\nint Main() {\n    let value = Pick(b'A', 66);\n    return value;\n}\n"
x = typed("conflict", pick, "Pick(b", 1)
test([x["type"] for x in rules(x, "argument_inference")] == ["byte", "int"], "conflict sources")
ref = x.get("diagnostic", {}).get("diagnostic_ref", "missing")
why = result("explain", f"explain conflict.lite --diagnostic {ref}", 1)
test(why.get("actual", {}).get("type") == "int" and why.get("expected", {}).get("status") == "blocked"
     and why.get("behavior_verified") is False and "rule" in why, "explain conflict")
fix = result("fix", f"context conflict.lite --intent fix --diagnostic {ref}", 1)
test(fix.get("contract", {}).get("params", [{}])[0].get("type") == "T" and
     fix.get("callers", [{}])[0].get("site", {}).get("start") == 94 and
     len(fix.get("snippets", [])) >= 3, "fix context")
result("stale", f"explain conflict.lite --no-gc --diagnostic {ref}", 2)
write("edited.lite", pick.replace("4200", "4220"))
result("changed", f"explain edited.lite --diagnostic {ref}", 2)

loop = 'void Take(move ListBuilder<int> b, int n) {\n    print($"{n}");\n}\n\nint Main() {\n    var b = ListBuilder<int>();\n    foreach (let n in [20, 22]) {\n        Take(move b, n);\n    }\n    return 42;\n}\n'
x = typed("loop", loop, "b, n", 1, "ownership")
test(x.get("ownership", {}).get("code") == "E0205" and
     all(rules(x, key) for key in ("previous_iteration_move", "loop_back_edge", "current_iteration_use")), "loop witness")
loan = "void Put(mut int x,int y){x=y;} int Main(){var n=0;Put(mut n,n);return n;}"
x = typed("loan", loan, "n);", 1, "ownership")
test(x.get("ownership", {}).get("code") == "E0204" and
     len([a for a in x.get("accesses", []) if a["action"] == "conflict"]) == 1 and
     any(e.get("mode") == "write" and e.get("borrow_until", {}).get("start") == start(loan, "Put(mut n")
         for e in rules(x, "conflicting_access")), "loan evidence")
mutable = "int Main(){var b=ListBuilder<int>();b.Add(b.Count);return 42;}"
x = typed("reserve", mutable, "Add", 0, "ownership")
test([a["action"] for a in x.get("accesses", []) if a["action"] in {"reserve","activate","release"}] ==
     ["reserve","activate","release"], "reservation order")
batch = (run / "batch.lite").read_text(encoding="utf-8")
x = typed("missing", batch.replace("[limit] ", ""), "ReportTo(mut", 1)
test(any(cap.get("reason") == "missing_capture" and "mode" not in cap
         for cap in x.get("captures", [])), "missing capture")
for case in ("contracts_ab", "contracts_ba"):
    src = (ROOT / "tests/checker/hand" / case / "main.lite").read_text(encoding="utf-8")
    x = typed(case, src, "Read(); }" + "\nint Main")
    test(len(x["call"]["contracts"]) == 2 and x["instances"][0]["declaration"] == "X.Read", case)
for label, part in (("list", "[]"), ("none", "None")):
    x = typed(label, "int Main(){let xs: List<int> = [];let y: int? = None; return 0;}", part)
    test(x.get("actual", {}).get("origin") == "context" and x.get("conversion", {}).get("kind") == "contextual",
         label + " contextual")
# Only the first two targets complete analysis. Shared source remains
# navigable for the third, but cannot borrow a successful instance.
write("lite.toml", '[project]\nname="demo"\nsource="src"\n[targets]\na="cmd.a"\nb="cmd.b"\nc="cmd.c"\n')
module = "T Id<T>(T x){return x;} pub T Wrap<T>(T x){return Id(x);}"
(run / "src/lib").mkdir(parents=True)
write("src/lib/main.lite", module)
for target, expr in [("a", "lib.Wrap(42)"), ("b", "lib.Wrap(1)+lib.Wrap(b'A')"), ("c", "lib.Wrap(true)")]:
    (run / "src/cmd" / target).mkdir(parents=True)
    write(f"src/cmd/{target}/main.lite", "import lib; int Main(){return " + expr + ";}")
base_args = "type --project lite.toml --all-targets --file src/lib/main.lite --why --offset "
targets = result("targets", base_args + str(module.rindex("Id")), 1)["by_target"]
test(len(targets["a"].get("instances", [])) == 1 and len(targets["b"].get("instances", [])) == 2 and
     "instances" not in targets["c"] and targets["c"]["actual"]["type"] == "T" and
     targets["c"]["call"]["valid"], "isolated targets")
targets = result("arguments", base_args + str(module.index("x;}")), 1)["by_target"]
test({s["actual"] for s in targets["b"].get("specializations", [])} == {"byte", "int"} and
     "specializations" not in targets["c"], "isolated specialization")

questions = [{"id": "definition", "kind": "definition", "offset": 603},
             {"id": "call", "kind": "type", "span": [596, 648], "why": True},
             {"id": "permission", "kind": "ownership", "offset": 615}]
write("questions.json", json.dumps({"version": 2, "entry": "batch.lite", "questions": questions}))
group = ["query", "--batch", "questions.json", "--json-version", "2"]
full = invoke("group", group)
test(full["work"]["analyses"] == 1 and full["work"]["body_checks"] == 4, "one analysis")
test(full["results"][1]["result"] == samples["call"] and full["results"][2]["result"] == samples["permission"],
     "single versus batch")
cursor = ""
shown = 0
for i in range(32):
    args = group + ["--max-bytes", "4096"]
    if cursor:
        args += ["--cursor", cursor]
    page = invoke(f"page{i}", args)
    test((run / f"page{i}.json").stat().st_size <= 4096, "page bytes")
    test(page["page"]["start"] == shown, "non-overlapping pages")
    shown += page["page"]["returned"]
    cursor = page["page"].get("next_cursor", "")
    if not cursor:
        break
test(shown == full["page"]["total"], "all pages")
write("reverse.json", json.dumps({"version": 2, "entry": "batch.lite",
                               "questions": [*reversed(questions), {"kind": "type", "offset": 9, "id": "gap"}]}))
other = invoke("reversed", ["query", "--batch", "reverse.json"], 1)
test(other["results"][0]["result"] == samples["permission"] and
     other["results"][1]["result"] == samples["call"] and other["results"][3]["resolution"] == "missing",
     "independent question failure")
explicit = "T Id<T>(T x){return x;} int Main(){return Id<int>(42);}"
x = typed("explicit", explicit, "Id<int>")
test(rules(x, "explicit_type_argument") and not rules(x, "argument_inference"), "explicit type argument")
recursive = "int F(int x){if (x==0){return x;}return G(x-1);} int G(int y){return F(y);} int Main(){return F(2);}"
write("recursive.lite", recursive)
x = result("graph", "context recursive.lite --symbol F --intent change-signature --level expanded --json-version 2")
test(len(x.get("callers", [])) == 2 and len(x.get("callees", [])) == 1 and
     all("arguments" in item and "snippet" in item for item in x["references"]), "recursive graph")
for v in (1, 2):
    doc = invoke(f"extend{v}", ["context", "batch.lite", "--offset", "10", "--intent", "extend",
                               "--json-version", str(v)])
    ext = payload(doc)
    test(len(ext["instances"]) == 1 and ext["instances"][0]["declaration"] == "Total.Report"
         and ext["instances"][0]["caller_type_arguments"] == ["int", "Total"], "extend instances")
source = ('enum Fault { Empty }\nenum Outer { Wrapped(Fault) }\n'
          'int Read(int n) throws Fault { if (n == 0) { throw Fault.Empty; } return n; }\n'
          'int Wrap() throws Outer { return Read(1)?(Outer.Wrapped); }\n'
          'int Main() { return match (Read(42)) { Ok(x) => x, Err(_) => 0 }; }')
write("mapping.lite", source)
ctx = result("mapping", "context mapping.lite --symbol Read --intent change-signature --json-version 2")
test([x["error_handling"] for x in ctx["references"]] == ["map", "match"] and
     ctx["references"][0]["mapping"]["name"] == "Outer.Wrapped", "throw mapping")
source = ('import std.binary;\nint Read(ListView<byte> data, int offset) {\n'
          '    return match (binary.ReadU16LE(data, offset)) { Ok(x) => x, Err(_) => -1 };\n}\n'
          'int Main() { return 0; }\n')
write("binary.lite", source)
lo = start(source, "binary.Read")
binary = result("binary", f"type binary.lite --span {lo}..{lo+30} --why")
test(binary["call"]["error_handling"] == "match" and binary["call"]["valid"] and
     binary["call"]["declaration"] == {"file":"std.binary", "start":46, "end":55}, "match binding")
write("failures.txt", "\n".join(errors))
if errors:
    raise SystemExit(1)
print("QT passed")
