"""X02: hand-authored outcomes, including wrong causes and same-signature mutants."""
from trial import FIX, ROOT, PROJECT, diag, equal, parse, require, sources
from maintenance import historical


def mutate(source, change):
    equal(source.count(change["before"]), 1, "unique mutation")
    return source.replace(change["before"], change["after"])


def binary(t):
    spec = parse(t.read(FIX / "examples.json"))
    data = parse(t.read(ROOT / "docs/experiments" / spec["document"]))
    equal(data["subject"], "std.binary.ReadU16LE", "subject")
    good, bad = data["examples"]
    expected = data["declaration"]
    d = t.root / "valid"
    sources(d, {"main.lite": good["source"]})
    raw = t.read(t.source / "std/binary.lite")
    equal(raw[expected["start"]:expected["end"]], b"ReadU16LE", "declaration bytes")
    api = t.cli(d, "api", "std.binary")["result"]
    function, = [f for f in api["functions"] if f["name"] == expected["identifier"]]
    for field in ("module", "params", "throws", "requires_gc"):
        equal(function[field], expected[field], field)
    equal(function["definition"], dict(file="std.binary", start=46, end=55), "interface span")
    equal(function["return_type"], expected["result"], "result type")
    equal([v["name"] for v in api["enums"][0]["variants"]], ["OutOfBounds"], "error variants")
    mutation = spec["binary_mutation"]
    equal(good["expect"], dict(exit=0, stdout="4660 65298\n-1 -1\n", stderr=""), "frozen outcome")
    for name, text, out in [("valid", good["source"], good["expect"]["stdout"]),
                            ("mutant", mutate(good["source"], mutation), mutation["stdout"])]:
        cwd = t.root / name
        sources(cwd, {"main.lite": text})
        t.cli(cwd, "check", "main.lite", "--no-gc")
        binding = good["binding"]
        point = f"{binding['start']}..{binding['end']}"
        fact = t.cli(cwd, "type", "main.lite", "--span", point, "--why")["result"]
        equal(fact["call"]["error_handling"], binding["handling"], "error handling")
        equal(fact["call"]["declaration"], function["definition"], "binding")
        equal(fact["call"]["valid"], True, "valid call")
        for profile in ("dev", "release"):
            t.execute(cwd, t.build(cwd, "main.lite", profile=profile), 0, out)
    require(mutation["stdout"] != good["expect"]["stdout"], "undetected binary mutant")
    err = bad["expect"]
    cwd = t.root / "unhandled"
    sources(cwd, {"main.lite": bad["source"]})
    doc = t.cli(cwd, "check", "main.lite", "--no-gc", code=1)
    issue = diag(doc, err["code"], "main.lite", err["start"], err["end"])
    for key in ("reason", "phase"):
        equal(issue[key], err[key], f"specified {key}")
    rejected = t.cli(cwd, "build", "main.lite", "--no-cache", "--no-gc", code=1)
    require(not rejected.get("output") and rejected["publication"] != "published", "ran invalid input")
    other = bad["source"].replace("ReadU16LE", "ReadU16XX")
    sources(cwd, {"main.lite": other})
    wrong = t.cli(cwd, "check", "main.lite", "--no-gc", code=1)
    require(wrong["diagnostics"] and all(d["code"] != err["code"] for d in wrong["diagnostics"]),
            "accepted unrelated failure")
    return ["interface", "dev and release", "mutant distinguished", "E0801", "wrong cause rejected"]


def sort(t):
    spec = parse(t.read(FIX / "examples.json"))["merge"]
    module = t.read(t.source / spec["implementation"]).decode()
    probe = t.read(FIX / spec["input"]).decode()
    mutation = spec["mutation"]
    require(mutation["stdout"] != spec["stdout"], "undetected sort mutant")
    for name, code, out in [("original", module, spec["stdout"]),
                            ("unstable", mutate(module, mutation), mutation["stdout"])]:
        cwd = t.root / name
        sources(cwd, {"lite.toml": '[project]\nname="order"\nsource="src"\n[targets]\nprobe="probe"\n',
                      "src/probe/main.lite": probe, "src/semantics/merge/merge.lite": code})
        scope = [*PROJECT, "--target", "probe"]
        t.cli(cwd, "check", *scope, "--no-gc")
        t.execute(cwd, t.build(cwd, *scope), 0, out)
    return "same signature, equal-key order diverges inside [1,5), sentinels unchanged"


def trap(t):
    spec = parse(t.read(FIX / "examples.json"))["trap"]
    bad, _ = historical(t, spec["task"], spec["arm"])
    cwd = t.root / "empty"
    sources(cwd, {"main.lite": bad["source"]})
    t.cli(cwd, "check", "main.lite", "--no-gc")
    t.execute(cwd, t.build(cwd, "main.lite"), spec["exit"], spec["stdout"], spec["stderr"], [""])
    return "runtime bounds trap after two prints"
