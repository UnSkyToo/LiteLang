"""Run immutable v0.6 clients against explicit executables, staging only under V."""
import re
from pathlib import Path
import shutil
import sys
import tomllib

from evidence import ALL, OLD, REPORTS, ROOT, digest, load, platform, require, save
from probes import probe, replace


def script(a, label, argv, root=None, *, env=None, status=0):
    root = root or a.suite
    a.pin(root / argv[0])
    code, out, err = a.call(label, [sys.executable, "-I", "-B", *argv], root, timeout=3600, env=env)
    require(code == status, f"{label} exit {code}, expected {status}; "
            + (err.read_bytes()[-640:] or out.read_bytes()[-640:]).decode(errors="replace"))
    return out


def adapt(path, before, after):
    text = path.read_text("utf8")
    path.write_bytes(replace(text, before, after).encode())


def current_names(root):
    """Use the current architecture assertions only in the six-target copy."""
    cases = root / "tests/v04_protocol/cases.py"
    adapt(cases, '("checker", "lexer", "native", "parser", "resolver")',
          '("checker", "lexer", "lite", "native", "parser", "resolver")')
    path = cases.with_name("protocol.py")
    shutil.copyfile(ROOT / "tests/v04_protocol/protocol.py", path)
    # The original checker already validates endpoints and reachability.
    # Require each direct edge for its actual target even in --all-targets.
    adapt(path, '    calls = set()\n    for row in rows:', '''    if "lite" in entries:
        verify_backend(rows, declarations, reached, targets)
    calls = set()
    for row in rows:''')
    extra = Path(__file__).with_name("backend_calls.py").read_bytes()
    path.write_bytes(path.read_bytes() + b"\n\n" + extra)


def stage(a):
    root = a.work / "current"
    for folder in ("tests", "tools", "runtime", "examples"):
        shutil.copytree(a.suite / folder, root / folder)
    sources = a.args.source
    paths = [sources / "selfhost/lite.toml", *sorted((sources / "selfhost/src").rglob("*.lite")),
             *sorted((sources / "std").glob("*.lite"))]
    snapshot = {}
    for path in paths:
        key = path.relative_to(sources).as_posix()
        snapshot[key] = a.pin(path)
        dest = root / key
        dest.parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(path, dest)
        a.pin(dest, snapshot[key])
    save(root / "inputs.json", snapshot)
    return root


def wire(a, root, targets):
    from v06_events import REPORT, source, index, agree, audit_targets, frozen_results, unpack, digest
    project = root / "selfhost/lite.toml"
    expected = {name: "cmd." + name for name in targets}
    require(tomllib.loads(project.read_text("utf-8-sig"))["targets"] == expected, "incorrect target set")
    if targets == ALL:
        a.pin(ROOT / "tests/v04_protocol/protocol.py")
        current_names(root)
        a.pin(root / "tests/v04_protocol/protocol.py")
        adapt(root / "tests/checker/protocol/suite.py", 'old + ["checker", "native"]',
              'old + ["checker", "native", "lite"]')
        adapt(root / "tools/parser_conformance.py", 'targets += ("checker", "native")',
              'targets += ("checker", "native", "lite")')
    files = {p.relative_to(root).as_posix(): p.read_bytes()
             for folder in ("selfhost/src", "std") for p in (root / folder).rglob("*.lite")}
    sources = {k.removeprefix("selfhost/"): digest(v) for k, v in files.items() if k.startswith("selfhost/")}
    sources["lite.toml"] = digest(project.read_bytes())
    std = {Path(k).name: digest(v) for k, v in files.items() if k.startswith("std/")}
    prefix = "historical" if targets == OLD else "current"
    folder = a.work / (prefix + "-reports")
    folder.mkdir()
    for tool in REPORT:
        name = tool
        ref = a.args.reference / (name + "-reference.exe")
        a.pin(ref)
        require(a.pin(a.exe(name)) != a.pin(ref), f"{name} duplicate reference")
        path = REPORT[name]
        entry = REPORT[name].replace("-", "_").replace(".json", ".py")
        argv = ["tools/" + entry, "--reference", ref, "--" + name, a.exe(name), "--out", folder / path]
        if tool == "lexer":
            argv += ["--stress", "--lite", a.exe("lite")]
        elif tool == "parser":
            # Protocol 3 embeds all v2 fixtures with the explicit borrow-on-method projection.
            argv += ["--protocol", "3"]
        else:
            argv += ["--project", project]
        a.step(prefix + "-" + tool, lambda: str(script(a, prefix + "/" + tool, argv, root)))

    totals = {}
    for tool, path in REPORT.items():
        report = load(folder / path)
        cases = index(report, tool)
        if tool == "parser":
            import parser_conformance as parser
            for case in parser.V2["cases"](parser.CORPUS):
                require(cases[case.name]["sha256"] == digest(case.data), f"missing v2 input {case.name}")
        old = index(load(REPORTS / path), tool)
        expected_names = set(old)
        if tool in ("lexer", "parser"):
            expected_names = {k for k in old if not source(k)} | set(files)
            for k, data in files.items():
                got = digest(unpack(cases[k]["stdin"])) if tool == "lexer" else cases[k]["sha256"]
                require(got == digest(data), f"{tool} stale source {k}")
        elif targets == ALL:
            expected_names.add("selfhost-lite")
        agree(expected_names, cases.keys(), tool)
        if targets == OLD:
            for key, row in old.items():
                require(frozen_results(tool, row) == frozen_results(tool, cases[key]),
                        f"{tool} changed historical case {key}")
        if tool == "resolver":
            names, raw = cases, report["zlib_base64"]
            require(report["standard_library"] == {"std." + Path(k).stem: v for k, v in std.items()}, "name std")
        if tool == "checker":
            require(report["standard_library"] == std, "type std")
            stats = audit_targets(names, cases, raw, targets, sources, Path(report["evidence"]))
        totals[tool] = len(cases)
    save(folder / "targets.json", stats)
    return totals


def broken_target(a, root):
    src = a.work / "broken"
    shutil.copytree(root / "selfhost", src)
    changed = src / "src/cmd/lite/main.lite"
    before = changed.read_bytes()
    changed.write_bytes(before + b"\nint OracleRejected() { return false; }\n")
    for name in ("lexer", "lite", "all"):
        flags = ["--all-targets"] if name == "all" else ["--target", name]
        for tool in ("checker", "lite"):
            args = [a.exe(tool)] + (["check", "--json", "--json-version", "2"] if tool == "lite" else [])
            code, out, err = a.call("broken/" + name + "-" + tool,
                                    [*args, "--project", "lite.toml", *flags, "--no-gc"], src)
            require(code == int(name != "lexer") and not err.stat().st_size, f"{tool}/{name} exit {code}")
            if tool == "checker":
                import json
                with out.open("rb") as f:
                    errors = [row for row in map(json.loads, f) if row["event"] == "Diagnostic"]
            else:
                errors = load(out)["diagnostics"]
            require(len(errors) == code, f"{name} diagnostic count")
            if errors:
                loc = errors[0].get("primary", errors[0])
                start = changed.read_bytes().rindex(b"false")
                require(errors[0]["code"] == "E0104" and errors[0]["targets"] == ["lite"]
                        and loc["file"] == "src/cmd/lite/main.lite" and (loc["start"], loc["end"]) == (start, start+5),
                        str(errors[0]))
    return "only lite affected"


def language(a, smoke=False):
    for compiler in ("lite", "native"):
        # The complete entry returns a batch envelope even for one target.
        # Reuse the exact native validator after checking the extra fields.
        entry = Path("tools/v06_oracle.py")
        if compiler == "lite":
            entry = Path(shutil.copyfile(a.suite / entry, a.suite / "tools/oracle_batch.py"))
            adapt(entry, 'import oracle_cases as suite', 'import oracle_cases as suite\n'
                  'sys.path.insert(0, str(Path(__file__).resolve().parent))\n'
                  f'sys.path.insert(0, {str(Path(__file__).parent)!r})\nfrom checks import unpublished')
            adapt(entry, '        require(not obj.get("phases") and not obj.get("generation"), '
                  '"build phases after source error")', '        unpublished(obj, work)')
            adapt(entry, '    obj = parse(out)', '''    obj = parse(out)
    if code == 0:
        require(obj["status"] == "built" and obj["cache"]["enabled"] is False, "batch state")
        row, = obj["targets"]
        require(obj["outputs"] == [row] and row["cache"] == "disabled", "per-target cache")
        for key in ("config", "artifacts", "output", "sha256", "publication"):
            require(row[key] == obj[key], "batch disagrees on " + key)
        obj = dict(obj, status="passed", cache=row["cache"])''')
        for profile in (("dev",) if smoke else ("dev", "release", "size")):
            for probe_flag in ((True,) if smoke else (False, True)):
                slug = f"{compiler}-{profile}-" + ("probe" if probe_flag else "plain")
                args = [entry, "--native", a.exe(compiler), "--work", a.work / "language",
                        "--profile", profile]
                args += ["--probe"] if probe_flag else ["--holdout", "tests/v06/oracle/holdout.json"]
                if smoke:
                    args += ["--case", "add", "--case", "batch", "--case", "gc", "--case", "boundary"]
                a.step(slug, lambda: load(script(a, slug, args)))
    if smoke:
        return
    args = ["tools/checker_hand.py", "--checker", a.exe("checker"), "--lite", a.exe("lite"),
            "--native", "--native-driver", a.exe("native")]
    a.step("checker-hand", lambda: str(script(a, "checker-hand", args)))
    ref = a.args.reference / "checker-reference.exe"
    a.pin(ref)
    args = ["tools/v06_diagnostics.py", "--lite", a.exe("lite"), "--native", a.exe("native"),
            "--checker", a.exe("checker"), "--reference", ref, "--work", a.work / "diagnostics"]
    a.step("diagnostics", lambda: str(script(a, "diagnostics", args, env=a.reference_env())))


def clients(a):
    """Frozen CLI tests. Cargo compiles only the test side, in its own target tree."""
    from ledger import GROUPS, read_raw
    client = a.work / "client"
    client.mkdir()
    for name in ALL:
        path = a.exe(name)
        a.pin(Path(shutil.copyfile(path, client / path.name)), digest(path))
    builders = a.bin / "builders.txt"
    if builders.is_file():
        a.pin(Path(shutil.copyfile(builders, client / builders.name)), a.pin(builders))
    groups = GROUPS
    tests = a.suite / "tests"
    changed = {}
    for path in (tests / "common/mod.rs", *(tests / (group + ".rs") for group in groups)):
        data = path.read_bytes()
        edits = data.count(b'CARGO_BIN_EXE_lite')
        if edits:
            path.write_bytes(data.replace(b'CARGO_BIN_EXE_lite', b'V_CLIENT_LITE'))
            changed[path.name] = edits
            a.pin(path)
    require(set(changed) == {"mod.rs", *(g + ".rs" for g in groups if g != "native")}, "missing CLI client")
    env = dict(a.reference_env(), V_CLIENT_LITE=str(client / "lite.exe"))
    command = [shutil.which("cargo"), "test", "--locked", "--offline", "--target-dir", a.work / "cargo",
               "--no-fail-fast", *[v for g in groups for v in ("--test", g)], "--", "--include-ignored"]
    code, out, err = a.call("clients", command, timeout=3600, env=env)
    read_raw(a.work, a.work / "clients.json")
    counts = re.findall(rb"test result: (?:ok|FAILED)\. (\d+) passed; (\d+) failed; (\d+) ignored", out.read_bytes())
    sums = [sum(int(c[i]) for c in counts) for i in range(3)]
    save(a.work / "client-counts.json", dict(passed=sums[0], failed=sums[1], ignored=sums[2], groups=len(counts)))
    passed = re.findall(rb"test result: ok\. (\d+) passed; 0 failed; 0 ignored", out.read_bytes())
    require(code == 0 and len(passed) == len(groups) and all(map(int, passed)),
            f"client exit {code}, passed/failed/ignored {sums}, complete {len(passed)}/{len(groups)}: {err.read_bytes()[-480:]}")
    return dict(groups=groups, substitutions=changed, passed=sum(map(int, passed)))


def differential(a, compiler):
    seed = a.args.reference / "lite.exe"
    require(a.pin(seed) != a.pin(a.exe(compiler)), "duplicate reference")
    env = dict(a.env, LITE_VERIFY_SEED=str(seed), LITE_VERIFY_NATIVE=str(a.exe(compiler)),
               LITE_VERIFY_ROOT=str(a.work / "differential" / compiler))

    entry = Path("tools/v06_diff.py")

    def run(label, *opts, code=0):
        out = script(a, compiler + "/" + label, [entry, *opts, "--json", "--max-bytes", "65536"],
                     env=env, status=code)
        result = load(out)
        require(result["code"] == code and result["ok"] is (code == 0), str(result))
        return result

    manual = a.args.mode in ("replay", "reduce")
    if manual:
        from v06_diff.suite import restore
        case, _ = restore(a.args.case)
        if case.kind != "slt-sle":
            return run(a.args.mode, "--" + a.args.mode, a.args.case)
    elif a.args.mode != "witness":
        a.step(compiler + "-differential", lambda: run("hand", "--diff"))
        a.step(compiler + "-metamorphic", lambda: run("random", "--random", "--fixed", "--seed", "70301", "--count", "2"))
    # The old deliberate IR mutation uses the reference side. This copy uses candidate IR.
    env["LITE_VERIFY_SEED"] = str(a.exe(compiler))
    local = a.work / ("inject-" + compiler)
    shutil.copytree(a.suite / "tools/v06_diff", local / "tools/v06_diff")
    shutil.copytree(a.suite / "tests/v06/diff", local / "tests/v06/diff")
    entry = Path(shutil.copyfile(a.suite / entry, local / entry))
    adapt(local / "tools/v06_diff/runner.py", 'report["backend"] == side', 'report["backend"] == "selfhost"')
    # Selfhost emits signed comparisons for foreach backedges too. Those
    # branch directly; the user predicate alone is stored as a bool.
    adapt(local / "tools/v06_diff/fault.py", "    require(len(sites) == 1,",
          '    if len(sites) > 1:\n'
          '        sites = [s for s in sites if ir[s.end():].split(b"\\n", 2)[1].strip().startswith(b"store i1 ")]\n'
          '    require(len(sites) == 1,')
    if manual:
        if a.args.mode == "reduce":
            return run("reduce", "--reduce", a.args.case)
        replay = run("replay", "--replay", a.args.case, code=1)
        require(replay["reproduced"] and replay["witness"], "injection no longer detected")
        return replay
    bad = run("inject", "--diff", "--case", "slt-sle", code=1)
    require(bad["witness"] is True and bad["signature"] == "extra-visit-zero", "wrong injected failure")
    reduced = run("reduce", "--reduce", bad["directory"])
    replay = run("replay", "--replay", reduced["directory"], code=1)
    require(replay["reproduced"] is True and replay["extra_visits"] == 1, "wrong reduced witness")
    return reduced


def suites(a):
    mode = a.args.mode
    for path in ("bin/llc.exe", "bin/opt.exe", "bin/lld-link.exe", "lib/lite_rt.lib", "lib/lite_gc.lib",
                 "lib/lite_rt_test.lib", "lib/lite_gc_test.lib"):
        a.pin(a.args.toolchain / path)
    a.pin(platform()[0])
    if mode == "smoke":
        root = stage(a)
        a.step("broken-target", lambda: broken_target(a, root))
        language(a, smoke=True)
        return
    if mode in ("clients", "equivalent", "full") and not a.args.raw:
        a.step("CLI-clients", lambda: clients(a))
    if mode in ("equivalent", "full"):
        from migration import equivalent
        a.step("equivalent", lambda: equivalent(a, a.args.raw or a.work))
    if mode in ("history", "full"):
        a.step("old-corpus", lambda: wire(a, a.suite, OLD))
    if mode in ("protocol", "abi", "full"):
        root = stage(a)
        if mode != "abi":
            a.step("six-targets", lambda: wire(a, root, ALL))
            a.step("broken-target", lambda: broken_target(a, root))
        if mode != "protocol":
            for kind in ("mirverify", "flow", "abi"):
                a.step(kind, lambda: probe(a, root, kind))
            for tool in ("native", "lite"):
                for name in ("control", "expr"):
                    args = [f"tests/v06/{name}/run.py", "--native", a.exe(tool)]
                    a.step(tool + "-" + name, lambda: str(script(a, tool + "-" + name, args, root)))
                args = ["tools/v06_query.py", "--native", a.exe(tool), "--out", a.work / ("query-" + tool)]
                a.step(tool + "-mir", lambda: str(script(a, tool + "-mir", args, root)))
    if mode in ("language", "full"):
        language(a)
    if mode in ("maintenance", "edits", "full"):
        from maintenance import replay, edits
        edits(a)
        if mode != "edits":
            replay(a)
    if mode in ("diff", "witness", "reduce", "replay", "full"):
        for compiler in (("lite", "native") if mode in ("full", "diff") else (a.args.compiler,)):
            a.step("diff-" + compiler, lambda: differential(a, compiler))
