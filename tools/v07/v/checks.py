"""Hand decisions. Never use output from another compiler to derive an expected answer."""
from pathlib import Path

import v06_oracle as oracle
from evidence import ALL, FIX, digest, load, require, save
import history


def controls(a):
    rejected = oracle.self_test()
    plan = [("one", "rejected"), ("two", "executed")]
    for label, bad in (("order", plan[::-1]), ("loss", plan[:1]), ("duplicate", plan + plan[1:]),
                       ("stage", [("one", "executed"), plan[1]])):
        try:
            ordered(plan, bad)
        except ValueError:
            rejected.append(label)
        else:
            raise ValueError("accepted " + label)
    good = dict(code="E0302", reason="division_by_zero", primary=dict(file="main.lite", start=39, end=40),
                message="division by zero", phase="type")
    case = load(FIX / "numeric.json")["reject"][1]
    diagnostic(case, good, "check")
    for label, edit in (("cause", dict(reason="integer_overflow")), ("phase", dict(phase="parse")),
                        ("code", dict(code="E0301"))):
        try:
            diagnostic(case, dict(good, **edit), "check")
        except ValueError:
            rejected.append(label)
        else:
            raise ValueError("accepted " + label)
    stale = a.work / "stale.exe"
    stale.write_bytes(b"first")
    original = digest(stale)
    stale.write_bytes(b"other")
    try:
        identity(stale, original)
    except ValueError:
        rejected.append("stale-executable")
    else:
        raise ValueError("accepted stale executable")
    from compare import first_delta
    other = a.work / "other.exe"
    other.write_bytes(b"otHer")
    require(first_delta(stale, other)["offset"] == 2, "wrong binary delta")
    rejected.append("same-size-artifact")
    trial = a.work / "not-published"
    trial.mkdir()
    failed = dict(status="source_error", publication="not_published", ok=False, phases=[], artifacts={},
                  output="", generation="v-staged", manifest=str(trial / "current.json"))
    unpublished(failed, trial)
    for label, change in (("unexpected-publication", dict(publication="published")),
                          ("generated-after-error", dict(commands=["llc"])),
                          ("stale-output", dict(output="bad.exe")),
                          ("stale-manifest", dict(manifest=str(stale)))):
        try:
            unpublished(dict(failed, **change), trial)
        except ValueError:
            rejected.append(label)
        else:
            raise ValueError("accepted " + label)
    return rejected


def ordered(plan, actual):
    require(plan and plan == actual and len(set(plan)) == len(plan), f"wanted {plan}, got {actual}")


def identity(path, sha):
    require(digest(path) == sha, f"stale artifact {path}")


def unpublished(obj, work):
    """A batch may allocate a staging ID before analysis. No generation may survive a rejection."""
    require(obj["status"] == "source_error" and obj["ok"] is False
            and obj["publication"] == "not_published", "wrong rejection or publication state")
    for field in ("output", "artifacts", "sha256", "phases", "commands"):
        require(not obj.get(field), f"rejected input reported {field}")
    pointer = obj.get("manifest")
    if pointer:
        path = Path(pointer)
        require(path.is_absolute() and path.resolve().is_relative_to(work.resolve())
                and not path.exists(), "published or foreign manifest")
    if obj.get("generation"):
        name = obj["generation"]
        require(pointer and Path(name).name == name and not (path.parent / name).exists()
                and not any(p.name == name for p in work.rglob("*")), "retained staged generation")
    if "outputs" in obj:
        require(obj["outputs"] == obj["targets"] and len(obj["outputs"]) == 1,
                "missing or duplicate rejection")
        row = obj["outputs"][0]
        require(row["diagnostics"] == obj["diagnostics"], "inconsistent target diagnostics")
        unpublished(row, work)


def fresh(a, label, compiler, data, profile="release"):
    directory = a.work / "build" / label
    directory.mkdir(parents=True)
    file = directory / "main.lite"
    file.write_bytes(data)
    args = [a.exe(compiler), "build", "main.lite", "--json", "--json-version", "2",
            "--no-cache", "--debug", "none", "--profile", profile, "--linker", "lld", "--no-gc"]
    rc, out, err = a.call(label + "/build", args, directory)
    report = oracle.parse(out.read_bytes())
    require(rc == 0 and not err.stat().st_size and report["ok"] is True and report["version"] == 2
            and report["publication"] == "published" and report["diagnostics"] == []
            and report["backend"] == "selfhost", f"unexpected build {label}, exit {rc}")
    require(file.read_bytes() == data, "compiler changed source")
    exe = oracle.inside(directory, report["output"])
    require(exe.suffix == ".exe" and exe == oracle.inside(directory, report["artifacts"]["exe"]),
            "wrong executable")
    for key in ("ir", "object", "exe", "instances", "map"):
        path = oracle.inside(directory, report["artifacts"][key])
        identity(path, report["sha256"][key])
    return exe, report["sha256"]["exe"]


def run(a, label, built, args, stdin, code, stdout, stderr=""):
    directory = a.work / "program" / label
    directory.mkdir(parents=True)
    exe, sha = built
    identity(exe, sha)
    rc, out, err = a.call(label, [exe, *args], directory, stdin, timeout=10)
    require(rc == code, f"{label}: exit {rc}, expected {code}")
    oracle.compare(label + " stdout", stdout.encode(), out.read_bytes())
    oracle.compare(label + " stderr", stderr.encode(), err.read_bytes())
    require(not any(directory.iterdir()), "unexpected program side effects")


def variant(a, compiler):
    plan, actual = [], []
    for name, test in load(FIX / "boundaries.json").items():
        expected = test["changed" if name == a.args.mutation else "normal"]
        require(len(expected) == 3 and [i for i in range(3) if test["changed"][i] != test["normal"][i]] == [1],
                "broken equality witness")
        built = fresh(a, name, compiler, test["source"].encode())
        for n, text in enumerate(expected):
            key = f"{name}/{n}"
            plan.append((key, "executed"))
            run(a, key, built, ["x"] * n, b"", 42, text)
            actual.append((key, "executed"))
    ordered(plan, actual)
    return actual


def diagnostic(case, item, mode):
    name, _, code, start, end, reason, old_start, old_end = case
    raw = mode in ("native", "checker")
    if raw and code.startswith("E03"):
        code, start, end = "E0007", old_start, old_end
    if not raw and reason == "integer_range":
        reason = "integer_overflow"
    if name == "byte":
        reason = "initializer_type_mismatch"
    primary = item if mode == "checker" else item["primary"]
    require((item["code"], primary["file"], primary["start"], primary["end"]) == (code, "main.lite", start, end),
            f"{name} expected {code} [{start},{end}), got {item}")
    if mode in ("check", "checker", "native"):
        require(item.get("reason", item.get("message")) == reason, f"{name} wrong cause: {item}")
    if mode == "check":
        require(item.get("phase") == "type", f"{name} wrong phase")
    if name == "byte":
        require(any((p["file"], p["start"], p["end"]) == ("main.lite", 20, 24)
                    for p in item["related"]), "missing annotation")
        if mode == "check":
            require(item["related"][0].get("reason") == "local_annotation", "wrong annotation cause")
    require(not any(f.get("edits") for f in item.get("fixes", ())), "unexpected automatic edit")


def reject(a, case, mode):
    data = ("int Main() { " + case[1] + " }\n").encode()
    label = "numeric/" + case[0] + "/" + mode
    directory = a.work / "reject" / label
    directory.mkdir(parents=True)
    (directory / "main.lite").write_bytes(data)
    if mode == "checker":
        args = [a.exe("checker"), "main.lite", "--no-gc"]
    else:
        args = [a.exe("native" if mode == "native" else "lite"),
                "check" if mode == "check" else "build", "main.lite", "--no-gc", "--json", "--json-version", "2"]
        if mode != "check":
            args += ["--no-cache", "--linker", "lld", "--profile", "dev"]
    rc, out, err = a.call(label, args, directory)
    require(rc == 1 and not err.stat().st_size, f"expected source rejection, exit {rc}")
    if mode == "checker":
        events = [oracle.parse(line) for line in out.read_bytes().splitlines()]
        require(events[-1]["event"] == "Summary" and events[-1]["errors"] == 1
                and not events[-1]["truncated"], "checker summary")
        rows = [e for e in events if e["event"] == "Diagnostic"]
    else:
        obj = oracle.parse(out.read_bytes())
        require(obj["version"] == 2 and obj["ok"] is False and not obj.get("truncated"), "not rejected")
        if mode != "check":
            unpublished(obj, directory)
        rows = obj["diagnostics"]
    require(len(rows) == 1, "expected one cause")
    diagnostic(case, rows[0], mode)
    require([f.name for f in directory.rglob("*") if f.is_file()] == ["main.lite"]
            and (directory / "main.lite").read_bytes() == data, "wrote files after source error")
    return "rejected"


def runtime(a, compiler, profile):
    label = f"runtime/{compiler}/{profile}"
    built = fresh(a, label, compiler, (FIX / "numeric.lite").read_bytes(), profile)
    for i, (stdin, exit_code, stdout, fault) in enumerate(load(FIX / "numeric.json")["runtime"]):
        err = "lite: main.lite:" + fault + "\r\n" if fault else ""
        run(a, f"{label}/{i}", built, [], stdin.encode(), exit_code, stdout, err)
    return 8


def minimum_events(a, name):
    """Reduced from fast/01. Keep both answers, including disagreement on accepted input."""
    source = (FIX / (name + ".lite")).read_bytes()
    ref = a.args.reference / "checker-reference.exe"
    candidate = a.exe("checker")
    require(a.pin(ref) != a.pin(candidate), "duplicate checker reference")
    results = {}
    for side, tool in (("checker", candidate), ("reference", ref)):
        label = f"minima/{name}/{side}"
        wd = a.work / label
        wd.mkdir(parents=True)
        file = wd / "main.lite"
        file.write_bytes(source)
        args = [tool, file.name, "--no-gc"]
        code, out, err = a.call(label, args, wd)
        require(not code and not err.stat().st_size, f"{label} rejected valid input")
        rows = [oracle.parse(line) for line in out.read_bytes().splitlines()]
        end = rows.pop()
        code, out, err = a.call(label + "-count", [*args, "--count-only"], wd)
        require(not code and not err.stat().st_size and end == oracle.parse(out.read_bytes())
                and end["event"] == "Summary" and end["status"] == "ok" and not end["truncated"]
                and not end["errors"] and not end["blocked"] and file.read_bytes() == source,
                f"{label} invalid summary or changed source")
        if name == "minimum":
            results[side] = [r for r in rows if r["event"] == "Expression"
                             and (r["start"], r["end"]) == (21, 31)]
        else:
            results[side] = [r for r in rows if r["event"] == "Cleanup" and r["exit"] == "propagate"
                             and (r["start"], r["end"]) == (168, 175)]
    save(a.work / "minima" / name / "comparison.json", results)
    require(results["checker"] == results["reference"], f"{name} discrepancy: {results}")
    rows = results["checker"]
    require(len(rows) == 1, f"{name} missing or duplicated event")
    row = rows[0]
    if name == "minimum":
        require(row["role"] == "value" and row["type"] == "int" and row["status"] == "known"
                and "expected" in row, "invalid minimum integer operand")
    else:
        require(row["ordinal"] == 0 and row["path"] == "$temp[149..153]" and row["action"] == "drop"
                and row["owner"] == "caller" and row["origin"] == dict(file="main.lite", start=149, end=153),
                "missing cleanup for record base")
    return row


def schedule(a):
    mode = a.args.mode
    if mode in ("controls", "full"):
        a.step("controls", lambda: controls(a))
    if mode == "controls":
        return
    if mode == "full":
        for name in ALL:
            a.exe(name)
    if mode in ("protocol", "minima", "full"):
        for name in ("minimum", "with"):
            a.step("checker-" + name, lambda: minimum_events(a, name))
        if mode == "minima":
            return
    if mode in ("variant", "full", "smoke"):
        a.step("variant", lambda: variant(a, a.args.compiler))
    if mode in ("numeric", "full"):
        for case in load(FIX / "numeric.json")["reject"]:
            for kind in ("checker", "check", "native", "build"):
                a.step(f"{case[0]}-{kind}", lambda: reject(a, case, kind))
        for compiler in ("lite", "native"):
            for profile in ("dev", "release"):
                a.step(f"runtime-{compiler}-{profile}", lambda: runtime(a, compiler, profile))
    if mode in ("history", "full"):
        a.step("five", lambda: history.previous(a, a.bin, "wire"))
    if mode not in ("variant", "numeric"):
        from suites import suites
        suites(a)
