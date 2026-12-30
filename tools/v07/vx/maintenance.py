"""Portable parts of historical tasks, plus multi-target maintenance."""
from pathlib import Path
import os
import time

from trial import ALL, PROJECT, FIX, OLD, definition, diag, digest, equal, inputs, inside, parse, require, save, sources


def historical(t, n, group):
    record, = [r for r in parse(t.read(OLD / "sessions.json")) if (r["number"], r["group"]) == (n, group)]
    result = []
    for key in ("input", "answer"):
        path = OLD / str(n) / group / (key + ".json")
        raw = t.read(path)
        equal(dict(length=len(raw), sha256=digest(path)), record[key], f"{n}/{group}/{key}")
        result.append(parse(raw))
    return result


def history(t):
    # V replays the original compiler-specific fault injection. Recheck the
    # portable answers and the distinguishing inputs through this lite itself.
    for arm in ("plain", "why"):
        task, answer = historical(t, 1, arm)
        equal(answer["before"], task["editable"], "editable")
        equal(task["source"].count(answer["before"]), 1, "unique")
        text = task["source"].replace(answer["before"], answer["after"])
        cwd = t.root / arm
        sources(cwd, {"main.lite": text})
        doc = t.build(cwd, "main.lite")
        for arg, lines in [("", ""), ("A", "read\nmatch\n"), ("B", "read\n"),
                           ("中", "read\n"), ("🚀", "read\n")]:
            t.execute(cwd, doc, 42, f"start\n{lines}end\n", args=[arg])
        task, answer = historical(t, 7, arm)
        equal(answer["before"], task["editable"], "comparison")
        equal(answer["after"], answer["before"].replace(" sle ", " slt "), "fix")
        for variant, program in (("original", task["source"]), ("reduced", answer["reduced"])):
            work = cwd / variant
            sources(work, {"main.lite": program})
            doc = t.build(work, "main.lite")
            t.execute(work, doc, 42, "sum 0\n")
            visits = 2 if variant == "original" else 1
            t.execute(work, doc, 42, "visit 0\n" * visits + "sum 0\n", args=["x"])
    return "1 and 7 portable program probes, both arms. V owns frozen answer injection for all eight tasks."


def published(t, cwd, doc, exits):
    equal(doc["publication"], "published", "publication")
    pointer = inside(cwd, doc["manifest"])
    active = parse(pointer.read_bytes())
    equal(active["generation"], doc["generation"], "current generation")
    for data in (active, doc):
        equal([r["target"] for r in data["outputs"]], list(exits), "complete ordered targets")
    for live, built in zip(active["outputs"], doc["outputs"], strict=True):
        equal(live["output"], built["output"], "active path")
        equal(Path(live["output"]).parent.parent.name, doc["generation"], "fresh output")
        t.execute(cwd, live, exits[live["target"]])
    return pointer


def publication(t):
    cwd = t.root / "cache"
    before = "T Pick<T>(T a, T b) { return a; }\nint Main() { return Pick(42, 43); }\n"
    after = before.replace("return a;", "return b;")
    task, _ = historical(t, 6, "why")
    historical(t, 8, "plain")
    path = cwd / "src/two/entry.lite"
    sources(cwd, {"lite.toml": '[project]\nname="mini"\nsource="src"\n[targets]\ntwo="two"\none="one"\n',
                  "src/one/entry.lite": "int Main() { return 41; }\n", "src/two/entry.lite": before})
    args = ["build", *ALL, "--jobs", "1", "--why", "--linker", "lld", "--profile", "dev", "--debug", "none"]
    original = path.stat()
    equal(digest(path), task["why"]["before"]["sha256"], "task 6 base")

    def edit(text):
        path.write_bytes(text.encode())
        os.utime(path, ns=(original.st_atime_ns, original.st_mtime_ns))
        current = path.stat()
        for key in ("st_mtime_ns", "st_size", "st_ino"):
            equal(getattr(current, key), getattr(original, key), key)

    generations = []
    for name, rc in [("cold", 42), ("warm", 42), ("edited", 43), ("uncached", 43)]:
        if name == "edited":
            edit(after)
            equal(digest(path), task["why"]["after"]["sha256"], "task 6 edit")
            save(t.root / "edit.json", dict(size=path.stat().st_size, mtime_ns=path.stat().st_mtime_ns))
        doc = t.cli(cwd, *args, *(["--no-cache"] if name == "uncached" else []))
        pointer = published(t, cwd, doc, dict(one=41, two=rc))
        generations.append(pointer.read_bytes())
        for row in doc["outputs"]:
            rebuilt = name in ("cold", "uncached") or (name == "edited" and row["target"] == "two")
            equal([p["phase"] for p in row["phases"]], ["emit", "object", "link"], "phase order")
            if name != "uncached":
                equal([p["result"] for p in row["phases"]], ["rebuilt" if rebuilt else "hit"] * 3, name)
    edit(before)
    winner = generations[-1]
    # Reproduce the publication interleaving with two genuine, already
    # verified manifests. No dependency on the new driver's internal locks.
    def switch(data):
        temp = pointer.with_suffix(".vx")
        with temp.open("xb") as file:
            file.write(data)
        os.replace(temp, pointer)

    switch(generations[0])
    existing = set(cwd.glob(".lite/*/work-*")) | set(pointer.parent.glob("v-*"))

    def replace_during_build(process, record):
        deadline = time.monotonic() + 30
        while process.poll() is None and time.monotonic() < deadline:
            created = (set(cwd.glob(".lite/*/work-*")) | set(pointer.parent.glob("v-*"))) - existing
            if created:
                save(record / "interleave.json", dict(stage=list(created), winner=parse(winner)))
                switch(winner)
                return
            time.sleep(.002)
        raise ValueError("did not observe in-flight staging")

    other = pointer.parent / "other-owner.txt"
    other.write_bytes(b"keep\n")
    stale = t.cli(cwd, *args, "--no-cache", code=2, during=replace_during_build)
    equal(stale["publication"], "superseded", "stale request")
    equal(pointer.read_bytes(), winner, "winner replaced")
    with pointer.open("rb"):
        denied = t.cli(cwd, *args, "--no-cache", code=2)
    equal(denied["publication"], "not_published", "failed switch")
    equal(pointer.read_bytes(), winner, "denial changed publication")
    retry = t.cli(cwd, *args)
    published(t, cwd, retry, dict(one=41, two=42))
    for row in parse(winner)["outputs"]:
        t.execute(cwd, row, {"one": 41, "two": 43}[row["target"]])
    equal(other.read_bytes(), b"keep\n", "foreign data")
    return "6 cache replay and 8 simulated concurrent switch, denied replacement, retry"


def validate(files, expected, results, exits):
    equal(files, expected, "unauthorized change")
    equal(results, exits, "missing target or wrong program")


def reject(action):
    try:
        action()
    except ValueError:
        return
    raise ValueError("judge accepted negative control")


def whole(t, cwd, files, exits):
    for name in exits:
        doc = t.cli(cwd, "check", *PROJECT, "--target", name)
        equal(doc["coverage"]["targets"], [name], "target coverage")
        equal(doc["coverage"]["complete"], True, name)
    doc = t.cli(cwd, "check", *ALL)
    equal(doc["coverage"]["targets"], list(exits), "combined targets")
    equal(doc["coverage"]["complete"], True, "whole project")
    build = t.build(cwd, *ALL, "--jobs", "1")
    published(t, cwd, build, exits)
    validate(inputs(cwd), files, {row["target"]: exits[row["target"]] for row in build["outputs"]}, exits)


def project(t):
    fixture = parse(t.read(FIX / "project.json"))
    files, plan, exits = fixture["files"], fixture["rename"], fixture["exit"]
    dest = {key: value.replace("Bump", plan["to"]) for key, value in files.items()}
    cwd = t.root / "work"
    sources(cwd, files)
    whole(t, cwd, files, exits)
    for selector, extra, reason in [([*PROJECT, "--target", "one"], ["--allow-public"], "unselected_targets"),
                                     (ALL, [], "public_confirmation_required")]:
        request = ["rename", *selector, "--symbol", "lib.Bump", "--to", plan["to"], *extra]
        preview = t.cli(cwd, *request)["result"]
        require(reason in [b["reason"] for b in preview["apply_blocked"]], reason)
        denied = t.cli(cwd, *request, "--apply", "--plan-id", preview["plan_id"], code=1)
        equal(denied["result"]["applied"], False, "denied write")
        equal(inputs(cwd), files, "blocked rename")
    request = ["rename", *ALL, "--symbol", "lib.Bump", "--to", plan["to"], "--allow-public"]
    preview = t.cli(cwd, *request)["result"]
    equal(preview["applied"], False, "preview")
    equal(preview["affected_targets"], list(exits), "affected targets")
    changes = preview["changeset"]
    expected = sorted((file, *span, plan["to"]) for file, span in plan["spans"].items())
    actual = sorted((f["file"], e["start"], e["end"], e["replacement"])
                    for f in changes["files"] for e in f["edits"])
    equal(actual, expected, "cross-file byte edits")
    save(cwd / "changes.json", changes)
    impact = t.cli(cwd, "impact", *ALL, "--patch", "changes.json")["result"]
    equal(impact["after_ok"], True, "candidate analysis")
    equal(impact["after_coverage"]["targets"], list(exits), "candidate coverage")
    equal(impact["after_coverage"]["complete"], True, "candidate coverage")
    equal(impact["behavior_verified"], False, "impact must not infer execution")
    equal(inputs(cwd), files, "read-only preview")
    # The test writer can stage reviewed bytes, never apply an external plan.
    candidate = t.root / "isolated"
    sources(candidate, dest)
    whole(t, candidate, dest, exits)
    applied = t.cli(cwd, *request, "--apply", "--plan-id", preview["plan_id"])
    equal(applied["result"]["applied"], True, "explicit approval")
    whole(t, cwd, dest, exits)
    for target in exits:
        path = f"src/{target}/main.lite"
        answer = t.cli(cwd, "definition", *ALL, "--file", path, "--offset", "36")
        definition(answer["result"], plan["to"], "src/lib/add.lite", 8)
    return expected


def repair(t):
    fixture = parse(t.read(FIX / "project.json"))
    files, exits = fixture["files"], fixture["exit"]
    key = "src/two/main.lite"
    # A broken second target cannot be certified by checking the first.
    broken = dict(files)
    broken[key] = files[key].replace("41);", "41;")
    cwd = t.root / "repair"
    sources(cwd, broken)
    t.cli(cwd, "check", *PROJECT, "--target", "one")
    check = t.cli(cwd, "check", *ALL, code=1)
    at = broken[key].index("; }")
    cause = diag(check, "E0005", key, at, at + 1)
    equal(cause["expected"], [")"], "missing delimiter")
    equal(cause["targets"], ["two"], "broken scope")
    reason = ["explain", *ALL, "--diagnostic", cause["diagnostic_ref"], "--max-bytes", "4096"]
    detail = t.cli(cwd, *reason, code=1)["result"]
    for field in ("code", "primary", "diagnostic_ref", "reason"):
        equal(detail["diagnostic"][field], cause[field], "local evidence " + field)
    equal(detail["behavior_verified"], False, "explanation claimed execution")
    preview = t.cli(cwd, "fix", *ALL, code=1)["result"]
    equal(inputs(cwd), broken, "fix preview")
    change, = preview["changeset"]["files"]
    e, = change["edits"]
    equal((change["file"], e["start"], e["end"], e["replacement"]), (key, at, at, ")"), "fix")
    isolated = t.root / "isolated"
    sources(isolated, files)
    whole(t, isolated, files, exits)
    applied = t.cli(cwd, "fix", *ALL, "--apply")
    equal(applied["result"]["applied"], True, "fix apply")
    whole(t, cwd, files, exits)
    stale = t.cli(cwd, *reason, code=2)
    equal(stale["diagnostics"][0]["reason"], "stale_reference", "obsolete explanation")
    equal(t.cli(cwd, "fix", *ALL, "--apply")["result"]["groups"], [], "second application")
    fault = "int Main() { let x = 41; x += 1; return x; }\n"
    bad = t.root / "permissions"
    sources(bad, {"main.lite": fault})
    d = t.cli(bad, "check", "main.lite", code=1)
    equal([item["code"] for item in d["diagnostics"]], ["E0202"], "immutable local")
    t.cli(bad, "fix", "main.lite", "--apply", code=1)
    equal(inputs(bad), {"main.lite": fault}, "implicit permission change")
    borrow = "void Visit(mut int n) {}\nint Main() { let x = 41; Visit(mut x); return x; }\n"
    sources(bad, {"main.lite": borrow})
    d = t.cli(bad, "check", "main.lite", code=1)
    equal([item["code"] for item in d["diagnostics"]], ["E0201"], "writable borrow")
    t.cli(bad, "fix", "main.lite", "--apply", code=1)
    equal(inputs(bad), {"main.lite": borrow}, "implicit borrow permission")
    # These are real alternative programs. Even a passing run does not
    # authorize extra permissions or changing the independent oracle.
    escalation = fault.replace("let", "var")
    alternative = t.root / "escalation"
    sources(alternative, {"main.lite": escalation})
    t.execute(alternative, t.build(alternative, "main.lite"), 42)
    reject(lambda: validate(inputs(alternative), {"main.lite": fault}, exits, exits))
    reject(lambda: validate(files, files, {"one": 41}, exits))
    forged = {**fixture, "exit": {"one": 41, "two": 41}}
    save(alternative / "assertions.json", forged)
    reject(lambda: validate(files, files, parse((alternative / "assertions.json").read_bytes())["exit"], exits))
    return ["partial target rejected", "changed expectation rejected", "permission escalation rejected"]
