"""Check source and packaged documentation, including untracked delivery files."""
import argparse
import hashlib
import json
from pathlib import Path
import posixpath
import re
import subprocess
import sys
from urllib.parse import unquote, urlsplit
import zipfile

ROOT = Path(__file__).resolve().parents[1]
DIST = ROOT / "dist"
sys.path.insert(0, str(ROOT / "tools"))
from release06.integrity import (DRIVERS, FRONTENDS, KIT, PROGRAMS, RECORDS, SAMPLES, VERSION,
                                 check_evidence, describe_file, inventory, member, read_json, regular, toolchain)

REPORTS = {"conformance", "parser-conformance", "resolver-conformance", "checker-conformance",
           "ai", "ai-v03", "ai-v04", "ai-v05", "query-v05", "checker-hand", "checker-history", "practice-v05",
           "ast-replay", "resolve", "cost", "parse", "scan", "checker-bench", "events-current", "events-history", "native-rebuild"}
TEXT = {".md", ".rs", ".lite", ".c", ".h", ".py", ".ps1", ".toml", ".json", ".jsonl", ".txt", ".lock"}


def describe(data):
    return {"bytes": len(data), "sha256": digest(data)}


def fingerprint(files):
    # Bind the reports to this worktree, including new modules not yet in Git.
    return digest(json.dumps({name: digest((ROOT / name).read_bytes())
                              for name in sorted(files)}, sort_keys=True).encode())


def kit_sources(files):
    names = {name: name for name in files if (
        name.startswith(("examples/", "std/", "selfhost/src/", "tests/fixtures/v03/",
                         "tests/fixtures/v04/selfhost/", "tests/fixtures/v04/std/",
                         "tests/fixtures/v04/controls/")) and name.endswith((".lite", ".toml"))
        or name.startswith("runtime/") and name.count("/") == 1 and name.endswith((".c", ".h"))
        or name.startswith("docs/") and name.endswith((".md", ".json", ".jsonl"))
        or name.startswith("tests/v03_protocol/nodes") and name.endswith(".txt")
    )}
    for name in ("AGENTS.md", "selfhost/lite.toml", "tests/checker/protocol.md", "examples/batch.lite"):
        names[name] = name
    for stem in ("main", "sum", "ast"):
        names[f"examples/tree/{stem}.lite"] = f"tests/v03/{stem}.lite"
    for stem in ("lookup", "report"):
        names[f"examples/{stem}.lite"] = f"tests/v04_language/{stem}.lite"
    return names


def usage():
    return (ROOT / "tools/USAGE.md").read_text(encoding="utf8").replace("../docs/", "docs/").encode()


def checksum_list(z):
    return "".join(f"{digest(z.read(name))}  {name}\n"
                   for name in sorted(z.namelist()) if name != "SHA256SUMS").encode()


def check_history():
    # The historical reports, review snapshot and ZIPs must already be frozen.
    subprocess.run([sys.executable, "-I", ROOT / "tools/history_v04.py", "--reports"],
                   cwd=ROOT, check=True, stdout=subprocess.PIPE)
    inventory = json.loads((ROOT / "tests/fixtures/v04/inventory.json").read_bytes())
    for name, expected in inventory["reports"].items():
        if re.search(r"-0\.[1-4]\.0\.json$", name):
            assert describe((DIST / name).read_bytes()) == expected, name
    # Bind both copies of the v0.5 reports to the original delivery receipt.
    old = DIST / "reports-0.5.0"
    receipt = old / "delivery.json"
    assert describe_file(receipt)["sha256"] == "a40c260ecb09636a155118d8cb1d8bb6e17477e44ad17b89614f03478acbe0f7"
    assert describe_file(old / "summary.md")["sha256"] == "48dcff2d763336f3cd8852f6020b9b76dba413b1ac70353287b64aa2c3bf296b"
    release = read_json(receipt)["release"]
    for name, expected in {**release["reports"], "baseline.json": release["baseline"],
                           "delivery.json": describe_file(receipt)}.items():
        for base in (old, DIST):
            assert describe_file(base / name) == expected, name
    for name, expected in release["archives"].items():
        assert describe_file(DIST / name) == expected, name
    return {**inventory["packages"], **release["archives"]}


def git(*args):
    return subprocess.check_output(["git", *args], cwd=ROOT)


def digest(data):
    return hashlib.sha256(data).hexdigest()


def links(files, read):
    checked = 0
    errors = []
    for name in sorted(files):
        if not name.endswith(".md"):
            continue
        for line_no, line in enumerate(read(name).decode("utf-8-sig").splitlines(), 1):
            for ref in re.findall(r"\[[^\]\n]*\]\(([^)\n]+)\)", line):
                url = urlsplit(ref.strip("<>"))
                if not url.path or url.scheme or url.netloc:
                    continue
                path = posixpath.normpath(posixpath.join(posixpath.dirname(name), unquote(url.path)))
                checked += 1
                if path not in files and not any(f.startswith(path + "/") for f in files):
                    errors.append(f"{name}:{line_no} -> {ref}")
    if errors:
        raise ValueError("\n".join(errors))
    return checked


def source_files():
    paths = git("ls-files", "-co", "--exclude-standard", "-z").decode().split("\0")
    return {p for p in paths if p and (ROOT / p).is_file()}


def check_sources(files):
    subprocess.run(["git", "diff", "--check"], cwd=ROOT, check=True)
    subprocess.run(["git", "diff", "--cached", "--check"], cwd=ROOT, check=True)
    changed = set()
    for args in (("diff", "--name-only"), ("diff", "--cached", "--name-only"),
                 ("ls-files", "-o", "--exclude-standard")):
        changed.update(git(*args, "-z").decode().split("\0"))
    for name in sorted(files & changed):
        if Path(name).suffix not in TEXT:
            continue
        data = (ROOT / name).read_bytes()
        for line_no, line in enumerate(data.splitlines(), 1):
            if line.rstrip(b" \t") != line:
                raise ValueError(f"{name}:{line_no} trailing whitespace")
        if data.endswith(b"\n\n"):
            raise ValueError(f"{name} blank final line")
    return {"files": len(files), "checked_changes": len(files & changed), "sources_sha256": fingerprint(files),
            "links": links(files, lambda f: (ROOT / f).read_bytes())}


def check_log(checks, sources_sha256):
    assert checks and all(c["exit"] == 0 for c in checks), "missing or failed verification steps"
    cargo = {tuple(c["args"]) for c in checks if c["tool"] == "cargo"}
    for command in ("fmt --all -- --check", "clippy --locked --all-targets -- -D warnings",
                    "test --locked", "test --locked --all-targets -- --include-ignored",
                    "build --locked --bins --release"):
        assert tuple(command.split()) in cargo, command
    scripts = {Path(arg) for c in checks for arg in c["args"] if arg.endswith((".ps1", ".py"))}
    for name in ("runtime/tests/run.ps1", "runtime/tests/table.ps1", "runtime/tests/platform.ps1",
                 "tests/toolchain06/run.ps1", "runtime/tests/process.ps1", "runtime/tests/write.ps1",
                 "tests/v04_provider/check.py", "tools/history_v04.py", "tools/embed_std.py",
                 "tests/v03_protocol/test_conformance.py", "tests/v04_protocol/test_conformance.py",
                 "tools/checker_conformance.py", "tests/checker/bench/test_bench.py",
                 "tests/ai_v05/test_protocol.py", "tools/checker_hand.py", "tests/v06/delivery/test_delivery.py",
                 "tests/v06/events/test_events.py", "tests/v06/diff/test_diff.py",
                 "tests/v06/bootstrap/test_bootstrap.py", "tests/v06/measure/test_measure.py"):
        assert ROOT / name in scripts, name
    assert any(ROOT / "tests/toolchain06/run.ps1" in map(Path, c["args"]) and "-RebuildRuntime" in c["args"]
               for c in checks), "missing independent runtime rebuild"
    native = ROOT / "selfhost/.lite/native/native.exe"
    assert any(Path(c["tool"]) == native and c["args"] == ["--version"]
               and c["stdout"] == [f"native {VERSION}"] for c in checks), "driver version"
    for name in DRIVERS:
        args = ["build", "--project", "selfhost/lite.toml", "--target", name, "--no-gc"]
        assert any(Path(c["tool"]) == ROOT / "target/release/lite.exe" and c["args"] == args
                   for c in checks), name
    checker = ROOT / "selfhost/.lite/checker/checker.exe"
    for scope in ([["--target", name] for name in DRIVERS] + [["--all-targets"]]):
        args = ["--project", "selfhost/lite.toml", *scope, "--no-gc", "--count-only"]
        log, = (c for c in checks if Path(c["tool"]) == checker and c["args"] == args)
        assert len(log["stdout"]) == 1, scope
        summary = json.loads(log["stdout"][0])
        assert summary["event"] == "Summary" and summary["phase"] == "check" and summary["version"] == 1
        assert summary["errors"] == summary["blocked"] == 0, scope
        expected = sorted(DRIVERS) if scope == ["--all-targets"] else scope[1:]
        assert summary["targets"] == expected and summary["status"] == "ok" and not summary["truncated"]
    for script, flag in (("history_v04", "--reports"), ("checker_conformance", "--self-test"),
                         ("checker_hand", "--self-test"), ("embed_std", "--check")):
        assert any(ROOT / f"tools/{script}.py" in map(Path, c["args"]) and flag in c["args"]
                   for c in checks), script
    snapshots = [json.loads(c["stdout"][0])["repository"]["sources_sha256"] for c in checks
                 if ROOT / "tools/check_delivery.py" in map(Path, c["args"]) and "--packages" not in c["args"]]
    assert snapshots == [sources_sha256], "preflight and release inputs differ"


def check_packages(files, folder=DIST, *, staged=False):
    records = folder / RECORDS
    regular(folder)
    regular(records)
    baseline_file = member(records, "baseline.json")
    baseline = read_json(baseline_file)
    assert baseline["version"] == VERSION and baseline["sources_sha256"] == fingerprint(files), (
        "release input files changed since the clean build")
    archives = {name: describe_file(member(folder, name)) for name in (KIT, SAMPLES)}
    assert archives == baseline["archives"], "ZIPs do not match the tested candidates"
    programs = baseline["programs"]
    assert set(programs) == set(PROGRAMS)
    assert set(baseline["checker_targets"]) == set(DRIVERS)
    assert set(baseline["references"]) == set(FRONTENDS)
    if not staged or baseline["checks"]:
        check_log(baseline["checks"], baseline["sources_sha256"])
    for name, record in programs.items():
        assert len(record["build"]["samples_ms"]) == 5 and len(record["run"]["samples_ms"]) == 21, name
        assert record["text_bytes"] > 0 and record["instances"] > 0, name
        assert ("gc.obj" in record["objects"]) == (name == "cycle"), name
    assert {name + ".json" for name in REPORTS} == baseline["reports"].keys()
    for name, info in baseline["reports"].items():
        assert describe_file(member(records, name)) == info, name
    for label, targets in (("history", FRONTENDS), ("current", DRIVERS)):
        events = read_json(records / f"events-{label}.json")
        assert events["ok"] is True and not events["inventory"], label
        assert set(events["targets"]) == {*targets, "all"}, label
        if label == "current":
            assert set(events["reports"]) == {"conformance.json", "parser-conformance.json",
                                              "resolver-conformance.json", "checker-conformance.json"}
            assert all(baseline["reports"][n] == info for n, info in events["reports"].items()), label
    native = read_json(records / "native-rebuild.json")
    assert native["native_sha256"] == baseline["native_sha256"]
    assert native["build"]["backend"] == "selfhost" and native["build"]["ok"] is True
    assert native["status"] == "passed"
    assert len(native["streams"]) == native["compared_files"] == baseline["standalone"]["source_files"] > 0
    assert native["build"]["cache"] == "disabled"
    assert native["build"]["publication"] == "published" and native["build"]["status"] == "passed"
    assert native["build"]["sha256"]["exe"] == native["lexer"]["sha256"]
    assert native["build"]["config"]["locked"] and native["build"]["config"]["reproducible"]
    required = kit_sources(files)
    tools = toolchain(ROOT / "target/toolchain", ROOT / "runtime")
    with zipfile.ZipFile(folder / KIT) as z:
        names = inventory(z)
        fixed = {"lite.exe", "native.exe", "README.md", "SHA256SUMS"}
        licenses = baseline["licenses"]
        assert all(p.startswith("licenses/") and p.endswith((".txt", ".html")) for p in licenses)
        assert "licenses/rust/COPYRIGHT-library.html" in licenses
        assert any(p.startswith("licenses/serde_json-") for p in licenses)
        expected = fixed | required.keys() | licenses.keys() | tools.keys()
        assert names == expected, names ^ expected
        assert z.read("SHA256SUMS") == checksum_list(z)
        assert digest(z.read("lite.exe")) == baseline["compiler_sha256"]
        assert digest(z.read("native.exe")) == native["native_sha256"]
        for name, info in licenses.items():
            assert describe(z.read(name)) == info and info["bytes"] > 0, name
        for name, path in tools.items():
            assert describe(z.read(name)) == describe_file(path), name
        for name, src in sorted(required.items()):
            assert z.read(name) == (ROOT / src).read_bytes(), name
        assert z.read("README.md") == usage()
        assert z.read("examples/batch.lite") == z.read("tests/fixtures/v04/controls/sample.lite")
        assert {f"selfhost/src/cmd/{n}/main.lite" for n in DRIVERS} <= names
        total = links(names, z.read)
    with zipfile.ZipFile(folder / SAMPLES) as z:
        assert inventory(z) == {f"{name}.exe" for name in PROGRAMS}
        for name, record in programs.items():
            data = z.read(name + ".exe")
            assert len(data) == record["exe_bytes"] and digest(data) == record["sha256"], name
    return {"version": VERSION, "kit_files": len(names), "links": total,
            "standalone": list(PROGRAMS), "historic": check_history(), "archives": archives,
            "baseline": describe_file(baseline_file), "reports": baseline["reports"]}


def check_final_docs(files):
    report = f"docs/experiments/v{VERSION}-windows-x64.md"
    for name in ("README.md", "AGENTS.md", "tools/USAGE.md", "docs/README.md", report):
        assert name in files and VERSION in (ROOT / name).read_text(encoding="utf8"), name
    assert VERSION in usage().splitlines()[0].decode(), "old kit README"
    assert report in kit_sources(files), report
    for token in (KIT, SAMPLES, "native.exe", "toolchain", "MSVC", "SDK", "SHA256SUMS"):
        assert token.encode() in usage(), f"kit README missing {token}"


def receipt(folder, release):
    records = folder / RECORDS
    expected = {*release["reports"], "baseline.json", "evidence.json", "delivery.json"}
    found = {p.name for p in records.iterdir()}
    assert found == expected or (folder != DIST and found == expected - {"delivery.json"}), (
        "unexpected report directory contents")
    evidence = member(records, "evidence.json")
    baseline = read_json(records / "baseline.json")
    count = check_evidence(read_json(evidence), baseline, ROOT, folder)
    return dict(release=release, sources_sha256=baseline["sources_sha256"],
                evidence=describe_file(evidence), records=count)


def main():
    if not __debug__:
        raise RuntimeError("verification requires assertions")
    cli = argparse.ArgumentParser()
    cli.add_argument("--packages", nargs="?", const="", metavar="DIRECTORY",
                     help="review a pinned 0.8 package pair, or check the historical 0.7 workspace without a directory")
    cli.add_argument("--receipt", help="approved SHA-256 of DIRECTORY/result.json")
    cli.add_argument("--source", help="approved SHA-256 of the source manifest S")
    cli.add_argument("--verdict", help="approved SHA-256 of the independent criteria V")
    cli.add_argument("--require-current", action="store_true", help="also require the current packaged sources")
    args = cli.parse_args()
    pins = (args.receipt, args.source, args.verdict)
    if args.packages:
        if not all(re.fullmatch("[0-9a-f]{64}", pin or "") for pin in pins):
            cli.error("a package directory requires --receipt, --source and --verdict")
    elif any(pin is not None for pin in pins) or args.require_current:
        cli.error("approval hashes and --require-current require --packages DIRECTORY")
    files = source_files()
    result = {"repository": check_sources(files)}
    if args.packages:
        from release08.review import review
        result["package_review"] = review(Path(args.packages).resolve(strict=True), *pins, args.require_current)
    elif args.packages == "":
        # Keep the historical v0.6 helpers above for their frozen fixtures.
        # A previous release in dist must never satisfy the current gate.
        from release07.seal import verify
        result["release"] = verify(files)
    print(json.dumps(result, ensure_ascii=False))


if __name__ == "__main__":
    main()
