"""Verify the dd9983c regression inputs, never learn expectations from a new compiler."""

import argparse
from collections import Counter
from hashlib import sha256
import io
import json
from pathlib import Path
import re
import shutil
import subprocess
import tempfile
import zipfile


ROOT = Path(__file__).resolve().parents[1]
FIX = ROOT / "tests/fixtures/v04"
DIST = ROOT / "dist"
HISTORY = DIST / "history-0.4.0"
WORK = ROOT / "target/v06/events/history-v04"
OLD = ROOT / "target/v05/old"
REV = "dd9983c5db0e8f173e668d0f8cc413d4d13be99b"
TARGETS = ["lexer", "parser", "resolver"]
PROJECT = ["--project", "selfhost/lite.toml"]
ENTRY = "src/cmd/resolver/main.lite"
ORDER = "src/semantics/source/order.lite"
CHANGED = {66, 114, 151, 213}  # Four a.ByteLength / a.ByteAt uses in Before.
LOC = ("file", "start", "end")
SITE = (*LOC, "role")


def require(ok, message):
    if not ok:
        raise ValueError(message)


def read(path):
    return json.loads(path.read_bytes())


def info(data):
    return {"bytes": len(data), "sha256": sha256(data).hexdigest()}


def verify_file(path, expected):
    actual = info(path.read_bytes())
    require(actual == expected, f"{path}: expected {expected}, got {actual}")


def git_snapshot():
    paths = subprocess.check_output(
        ["git", "ls-tree", "-r", "-z", "--name-only", REV], cwd=ROOT
    ).decode().split("\0")[:-1]
    requests = "".join(f"{REV}:{p}\n" for p in paths).encode()
    out = io.BytesIO(subprocess.check_output(["git", "cat-file", "--batch"], cwd=ROOT, input=requests))
    files = {}
    for path in paths:
        _, kind, size = out.readline().split()
        files[path] = out.read(int(size))
        require(kind == b"blob" and out.read(1) == b"\n", path)
    return files


def verify_sources(inventory, files):
    require(inventory["revision"] == REV, "wrong revision")
    names = {p for p in files if p.startswith(("selfhost/", "std/"))}
    actual = {p.relative_to(FIX).as_posix() for d in ("selfhost", "std")
              for p in (FIX / d).rglob("*") if p.is_file() and ".lite" not in p.parts}
    require(names == actual, f"project membership: {names ^ actual}")
    for path in sorted(actual | set(inventory["corpus"])):
        require((FIX / path).read_bytes() == files[path], f"changed {path}")
    sizes = [f.stat().st_size for f in (FIX / "selfhost/src").rglob("*.lite")]
    require((len(sizes), sum(sizes)) == (25, 185880), "old selfhost source count/size")
    for path, (first, last) in inventory["assertions"].items():
        lines = files[path].splitlines(keepends=True)
        frozen = FIX / "assertions" / (Path(path).stem + ".txt")
        require(frozen.read_bytes() == b"".join(lines[first - 1:last]), f"changed {frozen}")
    for path, expected in inventory["inputs"].items():
        verify_file(FIX / ("controls" if path.endswith(".lite") else "") / path, expected)

    # A Windows-only test in one physical file is compiled for both crates.
    for path, marker in [("src/lib.rs", '#[path = "fix/fingerprint.rs"]\nmod digest;'),
                         ("src/main.rs", "mod fix;"), ("src/fix.rs", "mod fingerprint;")]:
        require(marker.encode() in files[path], path)
    tests = []
    for path, data in files.items():
        if not path.endswith(".rs"):
            continue
        source = data.decode()
        for match in re.finditer(r"#\[test\]\s*(#\[ignore[^\n]+\]\s*)?fn (\w+)\(", source):
            line = source.count("\n", 0, match.start()) + 1
            group = "native" if match[1] else "regular"
            targets = [" (lib)", " (bin:lite)"] if path == "src/fix/fingerprint.rs" else [""]
            tests.extend(f"{group} {path}:{line} {match[2]}{suffix}" for suffix in targets)
    require(tests == (FIX / "rust-tests.txt").read_text().splitlines(), "Rust test inventory")
    require(Counter(t.split()[0] for t in tests) == {"regular": 379, "native": 69}, "test counts")


def verify_reports(inventory, files, rows):
    for name, expected in inventory["reports"].items():
        verify_file(HISTORY / name, expected)
    review = read(HISTORY / "review.json")
    require(len(review) == 29, "review documents")
    for name, expected in review.items():
        verify_file(HISTORY / "review" / name, expected)
    for name, expected in inventory["packages"].items():
        verify_file(DIST / name, expected)
    for name, expected in read(HISTORY / "delivery.json")["release"]["archives"].items():
        require(inventory["packages"][name] == expected, name)
    for old in read(HISTORY / "previous-0.3.0.json"):
        name = old["Path"].replace("\\", "/").split("/")[-1]
        path = DIST / ("baseline-0.3.0.json" if name == "baseline.json" else name)
        require(info(path.read_bytes())["sha256"] == old["Hash"].lower(), name)
    for name, total in [("conformance", 877), ("parser-conformance", 199),
                        ("resolver-conformance", 57)]:
        report = read(HISTORY / (name + ".json"))
        cases = report["cases"]
        require(report["ok"] and report["total"] == len(cases) == total, name)
        require(len({c["name"] for c in cases}) == total, f"{name} duplicate case")
        for case in cases:
            require(case.get("ok", True) and not case.get("failures"), case["name"])
    trials = read(HISTORY / "ai-v04.json")["trials"]
    require({k: len(v["rounds"]) for k, v in trials.items()} == {
        "rename": 1, "api": 2, "context": 1, "extend": 1, "concurrent": 1}, "old AI sessions")
    for name, count in [("ai", 3), ("ai-v03", 5), ("ast-replay", 2)]:
        require(len(read(HISTORY / (name + ".json"))) == count, name)
    # Check the tracked six-file baseline and the original records separately from the reports.
    source_info = read(HISTORY / "git.json")
    require(source_info == {p: info(data) for p, data in files.items()}, "historical Git inventory")
    for path, expected in source_info.items():
        if path.startswith(("tests/ai/", "tests/ai_v03/", "tests/ai_v04/", "tests/fixtures/v03/")):
            verify_file(ROOT / path, expected)
    observations = HISTORY / "observations"
    recorded = read(HISTORY / "observations.json")
    for path, expected in recorded["files"].items():
        verify_file(observations / path, expected)
    with zipfile.ZipFile(DIST / "lite-0.4.0-windows-x64.zip") as z:
        require(info(z.read("lite.exe")) == recorded["kit_compiler"], "kit compiler")
        for path in files:
            if path.startswith(("selfhost/", "std/")):
                require(z.read(path) == files[path], f"kit: {path}")
    require(recorded["compiler"] == inventory["programs"]["lite.exe"], "compiler identity")
    for target in [None, *TARGETS]:
        verify_definitions(rows, observations, target)
    require((observations / "kit.jsonl").read_bytes() == (observations / "definition.jsonl").read_bytes(),
            "release kit query mismatch")


def key(row, fields=SITE):
    return tuple(row[k] for k in fields)


def load_bindings():
    rows = [json.loads(line) for line in (FIX / "bindings.jsonl").read_bytes().splitlines()]
    require(len({key(r) for r in rows}) == len(rows) == 2407, "duplicate or missing bindings")
    require(Counter(r["role"] for r in rows) ==
            {"read": 1288, "call": 1015, "write": 67, "field": 37}, "name roles")
    require(Counter(r["definition"].get("kind", "builtin") for r in rows) ==
            {"field": 1249, "method": 667, "builtin": 491}, "definition classes")
    require(Counter(t for r in rows for t in r["targets"]) ==
            {"lexer": 177, "parser": 1360, "resolver": 2279}, "target coverage")
    sources = {f.relative_to(FIX / "selfhost").as_posix(): f.read_bytes()
               for f in (FIX / "selfhost/src").rglob("*.lite")}
    sources.update({"std." + f.stem: f.read_bytes() for f in (FIX / "std").glob("*.lite")})

    def spelling(site):
        file, start, end = key(site, LOC)
        require(0 <= start < end <= len(sources[file]), site)
        return sources[file][start:end].decode()

    for row in rows:
        d = row["definition"]
        name = d["builtin"].split(".")[-1] if "builtin" in d else spelling(d)
        require(name == spelling(row), row)
    return rows


def options(target):
    return PROJECT + (["--target", target] if target else ["--all-targets"])


def prepare(directory, case):
    host = directory / "selfhost"
    shutil.copytree(FIX / "selfhost", host, ignore=shutil.ignore_patterns(".lite"))
    if case == "other":
        with (host / ENTRY).open("ab") as f:
            f.write(b"\nint UnrelatedError() { return true; }\n")
    elif case == "signature":
        path = host / ORDER
        path.write_bytes(path.read_bytes().replace(b"Before(string a,", b"Before(bool   a,"))
    elif case == "inputs":
        path = host / ENTRY
        path.write_bytes(path.read_bytes().replace(b"inputs.Add(arg)", b"inputs.Add(true)"))


def capture(directory, name, args, code, stdin=b""):
    result = subprocess.run(args, cwd=directory, input=stdin, capture_output=True, timeout=180)
    if stdin:
        (directory / (name + ".stdin")).write_bytes(stdin)
    (directory / (name + ".stdout")).write_bytes(result.stdout)
    (directory / (name + ".stderr")).write_bytes(result.stderr)
    with (directory / "commands.jsonl").open("a", encoding="utf-8", newline="\n") as log:
        log.write(json.dumps(dict(name=name, argv=list(map(str, args)), exit=result.returncode,
                                  stdout=info(result.stdout), stderr=info(result.stderr))) + "\n")
    require(result.returncode == code and not result.stderr,
            f"{directory}/{name}: expected exit {code}, got {result.returncode}, {result.stderr[:200]}")
    return result.stdout


def legacy_controls(work, lite):
    def query(name, args, exit_code):
        return json.loads(capture(directory, name, [lite, *args, "--no-gc", "--json"], exit_code))

    for case, code in [("two-phase", "E0204"), ("concrete", "E1001"), ("interface", "E0005"),
                       ("interface-method", "E0005"), ("sample", "E0005")]:
        directory = work / case
        directory.mkdir()
        shutil.copyfile(FIX / "controls" / (case + ".lite"), directory / "main.lite")
        result = query("check", ["check", "main.lite"], 1)
        require(result["diagnostics"][0]["code"] == code, case)

    for first, second in ["AB", "BA"]:
        directory = work / (first + second)
        directory.mkdir()
        source = (FIX / "controls/multi.lite").read_bytes().replace(
            b"where T : A, B", f"where T : {first}, {second}".encode())
        (directory / "main.lite").write_bytes(source)
        result = query("definition", ["definition", "main.lite", "--offset",
                                      str(source.index(b"x.Read") + 2)], 0)
        require(result["symbol"]["qualified"] == f"main.{first}.Read", first)
        for symbol in (first, second):
            impl = query("impl-" + symbol, ["implementations", "main.lite", "--symbol",
                                            f"main.{symbol}.Read"], 0)
            expected = ["X.Read"] if symbol == first else []
            require([i["declaration"] for i in impl["instances"]] == expected, (first, symbol))

    for case, before, after, code in [("box", b"", b"", None),
                                      ("unrelated", b"4200", b"true", "E0104"),
                                      ("arity", b"Get();", b"Get(1);", "E0109")]:
        directory = work / case
        directory.mkdir()
        source = (FIX / "controls/box.lite").read_bytes().replace(before, after)
        (directory / "main.lite").write_bytes(source)
        result = query("definition", ["definition", "main.lite", "--offset", "152"], int(bool(code)))
        if code:
            require(result["resolution"] == "deferred" and
                    result["diagnostics"][0]["code"] == code, case)
        else:
            require(result["symbol"]["qualified"] == "main.Box.Get", case)

    for case in ["clean", "other", "signature", "inputs"]:
        directory = work / case
        prepare(directory, case)
        status = int(case != "clean")
        checked = query("check", ["check", *options(None)], status)
        require([t["target"] for t in checked["targets"] if t["ok"]] == TARGETS[:3-status], case)
        errors = checked["diagnostics"]
        if case == "signature":
            require({d["primary"]["start"] for d in errors if d["code"] == "E0108"
                     and d["primary"]["file"] == ORDER} == CHANGED, case)
            continue
        if status:
            at = 1383 if case == "other" else 584
            require(len(errors) == 1 and errors[0]["code"] == "E0104" and
                    key(errors[0]["primary"], LOC) == (ENTRY, at, at + 4), case)
        args = ["context", *options(None), "--file", ENTRY, "--offset", "580", "--intent", "inspect"]
        result = query("context", args, status)
        size = (directory / "context.stdout").stat().st_size
        require(size == {"clean": 714, "inputs": 167820, "other": 167818}[case], f"{case}: {size}")
        if case == "inputs":
            result = query("budget", [*args, "--max-bytes", "16384"], 2)
            require(result["diagnostics"][0]["code"] == "E9001", case)
        if case == "other":
            for target, count in [(None, 995), ("resolver", 2279)]:
                result = query(target or "all", ["definition", *options(target), "--file", ENTRY,
                                                  "--offset", "580"], 1)
                missing = [b for b in result["coverage"]["blocked"] if b["reason"] == "receiver_type"]
                require(result["resolution"] == "deferred" and len(missing) == count, target)
                for file, at in [("src/semantics/source/load.lite", 2773),
                                 ("src/syntax/ast/ast.lite", 15380)]:
                    probe = query(f"{target or 'all'}-{at}", ["definition", *options(target),
                                                              "--file", file, "--offset", str(at)], 1)
                    resolved = not target and at == 15380
                    require(probe["resolution"] == ("resolved" if resolved else "deferred"), (target, at))


def verify_definitions(rows, directory, target, run=False):
    """Compare the merged query and each separate target without summing shared sites."""
    path = directory / ((target or "definition") + ".jsonl")
    selected = [r for r in rows if target is None or target in r["targets"]]
    if run:
        with path.open("xb") as stream:
            for row in selected:
                command = [OLD / "lite.exe", "definition", *options(target), "--no-gc", "--json",
                           "--file", row["file"], "--offset", str(row["start"])]
                stream.write(subprocess.check_output(command, cwd=FIX, timeout=60))
    snapshot = None
    with path.open("rb") as stream:
        for row, line in zip(selected, stream, strict=True):
            response = json.loads(line)
            snapshot = snapshot or response["snapshot"]
            use = response["use"]
            symbol = response["symbol"]
            definition = dict(symbol["definition"])
            if symbol["kind"] != "builtin":
                definition.update(kind=symbol["kind"], module=symbol["module"])
            require(response["resolution"] == "resolved" and response["snapshot"] == snapshot
                    and response["coverage"]["complete"] and not response["diagnostics"]
                    and use["source"] == "types" and key(row) == key(use)
                    and use["targets"] == ([target] if target else row["targets"])
                    and row["definition"] == definition, (path, row, response))


def legacy(work, inventory, rows):
    for program, expected in inventory["programs"].items():
        verify_file(OLD / program, expected)
    require(capture(work, "version", [OLD / "lite.exe", "--version"], 0) == b"lite 0.4.0\n", "version")
    legacy_controls(work, OLD / "lite.exe")
    archive = DIST / "lite-samples-0.4.0-windows-x64.zip"
    verify_file(archive, inventory["packages"][archive.name])
    with zipfile.ZipFile(archive) as z:
        for name in TARGETS:
            (work / (name + ".exe")).write_bytes(z.read(name + ".exe"))
    for name, source in [("lexer", b"a->b"), ("parser", b"int Main() { return 1; }")]:
        ref = capture(work, name + "-ref", [OLD / (name + "-reference.exe")], 0, source)
        raw = capture(work, name, [work / (name + ".exe")], 0, source)
        events = list(map(json.loads, raw.splitlines()))
        require(events == list(map(json.loads, ref.splitlines())), name)
        if name == "lexer":
            require([(e["start"], e["end"]) for e in events if e["kind"] == "Symbol"]
                    == [(1, 2), (2, 3)], "old arrow tokens")
        else:
            require(events[-1] == dict(event="Summary", version=2, status="ok", bytes=24,
                                       nodes=7, errors=0, truncated=False), "old parser v2")
    for case in ("clean", "other"):
        streams = []
        for label, resolver in [("reference", OLD / "resolver-reference.exe"),
                                ("standalone", work / "resolver.exe")]:
            raw = capture(work / case, label, [resolver, *options(None)], 0)
            streams.append([json.loads(line) for line in raw.splitlines()])
        require(streams[0] == streams[1], f"{case} name streams differ")
        uses = [event for event in streams[0] if event.get("state") == "deferred"]
        for row, use in zip(rows, uses, strict=True):
            require(key(row) == key(use) and row["module"] == use["module"]
                    and row["targets"] == use["targets"] and use["reason"] == "receiver_type", use)
        require(streams[0][-1]["deferred"] == 2407 and streams[0][-1]["errors"] == 0, case)


def expand(rows, target):
    return {(t, *key(r)): r["definition"] for r in rows for t in r["targets"]
            if target is None or t == target}


def standard_extensions():
    """Only resolver imports env and fs in dd9983c. Check every appended member independently."""
    for name, receiver, member, declaration, kind in (
            ("env", "result", "Present", "int Present;", "field"),
            ("env", "result", "Value", "string Value;", "field"),
            ("fs", "writer", "WriteUtf8", "pub mut void WriteUtf8(", "method"),
            ("fs", "writer", "WriteBytes", "pub mut void WriteBytes(", "method")):
        path = Path("std") / (name + ".lite")
        data = (ROOT / path).read_bytes()
        original = (FIX / path).read_bytes()
        require(data.startswith(original), f"changed historical prefix of {path}")
        module = "std." + name

        def spot(text):
            needle = text.encode()
            require(data.count(needle) == 1, f"ambiguous {path}: {text}")
            start = data.index(needle) + text.index(member)
            require(start >= len(original), f"not an extension: {text}")
            return dict(file=module, start=start, end=start + len(member))

        yield dict(**spot(receiver + "." + member), module=module, targets=["resolver"],
                   role="call" if kind == "method" else "read",
                   definition=dict(**spot(declaration), kind=kind, module=module))


def check_events(events, rows, case, target):
    """Compare the historical projection of tests/checker/protocol.md, separately per target."""
    expected = expand(rows, target)
    selected = [target] if target else TARGETS
    seen = set()
    errors = []
    blocked = 0
    calls = set()
    counts = Counter()
    for event in events[:-1]:
        family = event["event"]
        require(family != "Summary", "early Summary")
        counts[family] += 1
        targets = event["targets"]
        require(targets and sorted(set(targets)) == targets and set(targets) <= set(selected), event)
        if family == "Diagnostic":
            require(targets == ["resolver"], event)
            errors.append((event["code"], *key(event, LOC)))
        if family == "Call" and event["file"] == ORDER and event["start"] in (659, 823):
            at = (event["start"], event["end"])
            require(at not in calls and targets == ["resolver"] and
                    event["valid"] is (case != "signature"), f"Before call: {event}")
            calls.add(at)
        if family != "Binding":
            continue
        blocked += event["status"] == "blocked"
        for t in targets:
            site = (t, *key(event))
            require(site in expected and site not in seen, f"unexpected/duplicate {site}")
            seen.add(site)
            if case == "signature" and site[1] == ORDER and site[2] in CHANGED:
                require(event["status"] == "blocked" and event["declaration"] is None
                        and event["reason"] and not event["contracts"], f"stale {site}: {event}")
            else:
                require(event["status"] == "known" and event["reason"] == ""
                        and event["declaration"] == expected[site],
                        f"{site}: expected {expected[site]}, got {event}")
    missing = expected.keys() - seen
    require(not missing, f"{len(missing)} missing, first {min(missing, default=None)}")
    if "resolver" in selected:
        require(calls == {(659, 693), (823, 856)}, f"Before call sites: {calls}")
    summary = events[-1]
    require(summary["event"] == "Summary" and summary["phase"] == "check"
            and summary["version"] == 1 and summary["targets"] == selected
            and summary["truncated"] is False and summary["errors"] == len(errors)
            and summary["blocked"] == blocked and summary["status"] == (
                "ok" if case == "clean" else "error"), summary)
    require(all(summary["counts"][k] == v for k, v in counts.items())
            and sum(summary["counts"].values()) == len(events) - 1, summary)
    if case == "clean":
        require(not errors and not blocked, summary)
    elif case == "other":
        require(errors == [("E0104", ENTRY, 1383, 1387)] and not blocked, errors)
    else:
        expected_errors = [("E0108", *s[1:4]) for s in expected
                           if s[1] == ORDER and s[2] in CHANGED]
        expected_errors.extend([("E0104", ORDER, 666, 676), ("E0104", ORDER, 830, 842)])
        require(errors == sorted(expected_errors, key=lambda e: e[2]), errors)


def compare(work, rows, reference, checker, lite):
    for case in ("clean", "other", "signature"):
        directory = work / case
        prepare(directory, case)
        failures = []
        for target in ([None, *TARGETS] if case == "clean" else [None, "resolver"]):
            for label, program in [("reference", reference), ("checker", checker)]:
                name = label + "-" + (target or "all")
                try:
                    raw = capture(directory, name, [program, *options(target), "--no-gc"],
                                  int(case != "clean"))
                    require(raw.endswith(b"\n") and b"\r" not in raw, "expected LF JSON Lines")
                    events = [json.loads(line) for line in raw.decode().split("\n")[:-1]]
                    check_events(events, rows, case, target)
                except (KeyError, TypeError, ValueError, IndexError, OSError, subprocess.TimeoutExpired) as error:
                    failures.append(f"{name}: {error}")
            if failures:
                break
        if lite and case == "other":
            try:
                result = capture(directory, "reject-build", [lite, "build", *options("resolver"),
                                                              "--no-gc", "--json"], 1)
                require(any(d["code"] == "E0104" for d in json.loads(result)["diagnostics"])
                        and not list(directory.rglob("*.exe")), "invalid target built")
            except (KeyError, TypeError, ValueError, OSError, subprocess.TimeoutExpired) as error:
                failures.append(f"reject-build: {error}")
        if failures:
            (directory / "first-difference.txt").write_text("\n".join(failures) + "\n", encoding="utf8")
            raise ValueError(f"{directory}: {failures[0]}")


def main():
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("--reports", action="store_true", help="verify local reports and old ZIPs")
    cli.add_argument("--old", action="store_true", help="run the old counterexamples and resolvers")
    cli.add_argument("--requery", action="store_true", help="repeat 6223 historical definition queries")
    cli.add_argument("--reference", type=Path)
    cli.add_argument("--checker", type=Path)
    cli.add_argument("--lite", type=Path, help="also verify rejection of the damaged resolver build")
    args = cli.parse_args()
    if bool(args.reference) != bool(args.checker) or (args.lite and not args.checker):
        cli.error("supply --reference and --checker together, optionally with --lite")
    inventory = read(FIX / "inventory.json")
    files = git_snapshot()
    verify_sources(inventory, files)
    rows = load_bindings()
    print("dd9983c inventory: 379 regular, 69 native, 2407 historical bindings (1916 + 491)")
    if args.reports:
        verify_reports(inventory, files, rows)
        print("A01: verified original reports, 877/199/57 cases, AI records and historical packages")
    if args.old or args.requery or args.reference:
        WORK.mkdir(parents=True, exist_ok=True)
        work = Path(tempfile.mkdtemp(dir=WORK))
        print(f"Evidence: {work}", flush=True)
        if args.old or args.requery:
            legacy(work, inventory, rows)
            print("Old controls and independent name streams passed")
        if args.requery:
            for target in [None, *TARGETS]:
                verify_definitions(rows, work, target, run=True)
            print("Merged and per-target historical queries passed")
        if args.reference:
            compare(work / "new", rows + list(standard_extensions()), args.reference.resolve(), args.checker.resolve(),
                    args.lite.resolve() if args.lite else None)
            print("Both checker projections passed the clean, unrelated and signature cases "
                  "(2407 frozen bindings and 4 additional standard library bindings)")
            if not args.lite:
                print("Skipped the damaged build check (no --lite)")


if __name__ == "__main__":
    main()
