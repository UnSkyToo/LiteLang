"""X01: bounded test-side per-target reuse for a fixed import graph."""
from hashlib import sha256
import json
from time import perf_counter_ns
import tracemalloc

from trial import PROJECT, definition, equal, inputs, require, save, sources


LIB = "src/lib/common.lite"
MORE = "src/lib/more.lite"
APP = "src/app/main.lite"
BASE = {
    "lite.toml": '[project]\nname="probe"\nsource="src"\n[targets]\napp="app"\nother="other"\n',
    APP: "import lib;\nint Main() { return lib.Answer(); }\n",
    "src/other/main.lite": "int Main() { return 7; }\n",
    LIB: "mutable type Cell { int Value; }\npub int Answer() { return Local(); }\nint Local() { return 42; }\n",
}


def sequence():
    yield "base", BASE, []
    moved = {**BASE, LIB: "// 移动🚀\r\n" + BASE[LIB]}
    yield "comment", moved, []
    yield "signature", {**moved, LIB: moved[LIB].replace("Answer()", "Answer(int n)")}, ["E0109"]
    yield "restore", moved, []
    gc = moved[LIB].replace("return 42;", "let box = shared Cell(42); return box.Value;")
    yield "private-gc", {**moved, LIB: gc}, ["E0501"]
    yield "duplicate", {**moved, MORE: "pub int Answer() { return 99; }\n"}, ["E0101"]
    yield "delete-duplicate", moved, []
    yield "delete-original", {**moved, LIB: "mutable type Cell { int Value; }\n",
                              MORE: "pub int Answer() { return 99; }\n"}, []
    # Qualified missing module members use E0604 (src/names/bind/uses.rs).
    yield "delete-last", {**moved, LIB: "mutable type Cell { int Value; }\n"}, ["E0604"]
    yield "restored", BASE, []


def analyze(t, cwd, target):
    scope = [*PROJECT, "--target", target]
    # Keep expected diagnostics out of the reuse key and out of the analysis.
    doc = t.cli(cwd, "check", *scope, "--no-gc", code=(0, 1))
    facts = {"check": doc}
    if target == "app":
        facts["allow_gc"] = t.cli(cwd, "check", *scope, code=(0, 1))
        if facts["allow_gc"]["ok"]:
            facts["binding"] = t.cli(cwd, "definition", *scope, "--file", APP,
                                     "--offset", str(BASE[APP].index("Answer")))
    return facts


def verify(target, facts, files, expected):
    errors = expected if target == "app" else []
    check = facts["check"]
    equal([d["code"] for d in check["diagnostics"]], errors, "no GC diagnostics")
    equal(check["coverage"]["targets"], [target], "target coverage")
    equal(check["coverage"]["complete"], not errors, "complete")
    if target != "app":
        return
    allowed = [] if errors == ["E0501"] else errors
    equal([d["code"] for d in facts["allow_gc"]["diagnostics"]], allowed, "GC allowed")
    if not allowed:
        equal(facts["allow_gc"]["result"]["requires_gc"], errors == ["E0501"], "GC dependency")
        file = LIB if "Answer" in files[LIB] else MORE
        definition(facts["binding"]["result"], "Answer", file, files[file].encode().index(b"Answer"))


def compare(t):
    # The graph is closed by construction, including the previously absent
    # more.lite. No resolver guesses for arbitrary projects. Retain only
    # successful observations and never use their IDs for edits.
    cache = {}
    measurements = []
    t.row["samples"] = measurements
    tracemalloc.start()
    try:
        for name, files, expected in sequence():
            cwd = t.root / "work"
            evidence = t.root / name
            evidence.mkdir()
            if MORE not in files and (cwd / MORE).exists():
                (cwd / MORE).rename(evidence / "removed.lite")
            sources(cwd, files)
            equal(inputs(cwd), files, "staged snapshot")
            for target, prefixes in [("app", ("src/app/", "src/lib/")), ("other", ("src/other/",))]:
                dependencies = {p: v for p, v in files.items() if p == "lite.toml" or p.startswith(prefixes)}
                key = sha256(json.dumps([t.pin(t.lite), target, dependencies], sort_keys=True).encode()).hexdigest()
                sample = dict(edit=name, target=target, key=key, dependencies=sorted(dependencies))
                measurements.append(sample)
                for mode in ("limited", "fresh"):
                    start = perf_counter_ns()
                    count = len(t.row["commands"])
                    tracemalloc.reset_peak()
                    if mode == "limited" and key in cache:
                        facts = cache[key]
                    else:
                        facts = analyze(t, cwd, target)
                        if mode == "limited" and facts["check"]["ok"]:
                            cache[key] = facts
                    sample[mode] = dict(ns=perf_counter_ns() - start,
                                        cli_calls=len(t.row["commands"]) - count,
                                        judge_peak_bytes=tracemalloc.get_traced_memory()[1])
                    save(evidence / f"{target}-{mode}.json", facts)
                    if mode == "limited":
                        reused = facts
                    else:
                        equal(reused, facts, f"{name} {target} full v2 comparison")
                        verify(target, facts, files, expected)
                if name == "base" and target == "app":
                    # Plans are never part of the cache. An edit that moves
                    # the declaration must invalidate this original plan.
                    rename = ["rename", *PROJECT, "--all-targets", "--symbol", "lib.Answer",
                              "--to", "Next", "--allow-public"]
                    plan = t.cli(cwd, *rename)["result"]["plan_id"]
                if name == "comment" and target == "app":
                    t.cli(cwd, *rename, "--apply", "--plan-id", plan, code=2)
                    equal(inputs(cwd), files, "stale plan wrote source")
            t.flush()
    finally:
        tracemalloc.stop()
    hits = sum(s["limited"]["cli_calls"] == 0 for s in measurements)
    require(hits >= 9, "no reuse of independent target")
    return dict(hits=hits, samples=len(measurements), scope="external CLI calls; memory is Python judge only")
