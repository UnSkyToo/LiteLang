"""Check source and packaged documentation, including untracked delivery files."""
import argparse
import hashlib
import json
from pathlib import Path
import posixpath
import re
import subprocess
import sys
import tempfile
from urllib.parse import unquote, urlsplit
import zipfile

ROOT = Path(__file__).resolve().parents[1]
DIST = ROOT / "dist"
VERSION = "0.5.0"
DRIVERS = ("lexer", "parser", "resolver", "checker")
PROGRAMS = ("add", "player", "builder", "cycle", *DRIVERS)
KIT = f"lite-{VERSION}-windows-x64.zip"
SAMPLES = f"lite-samples-{VERSION}-windows-x64.zip"
RECORDS = f"reports-{VERSION}"
REPORTS = {"conformance", "parser-conformance", "resolver-conformance", "checker-conformance",
           "ai", "ai-v03", "ai-v04", "ai-v05", "query-v05", "checker-hand", "checker-history", "practice-v05",
           "ast-replay", "resolve", "cost", "parse", "scan", "checker-bench"}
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
    return inventory["packages"]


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
                 "tests/v04_provider/check.py", "tools/history_v04.py", "tools/embed_std.py",
                 "tests/v03_protocol/test_conformance.py", "tests/v04_protocol/test_conformance.py",
                 "tools/checker_conformance.py", "tests/checker/bench/test_bench.py",
                 "tests/ai_v05/test_protocol.py", "tools/checker_hand.py"):
        assert ROOT / name in scripts, name
    snapshots = [json.loads(c["stdout"][0])["repository"]["sources_sha256"] for c in checks
                 if ROOT / "tools/check_delivery.py" in map(Path, c["args"]) and "--packages" not in c["args"]]
    assert snapshots == [sources_sha256], "preflight and release inputs differ"


def check_packages(files, folder=DIST):
    baseline = json.loads((folder / "baseline.json").read_bytes())
    assert baseline["version"] == VERSION and baseline["sources_sha256"] == fingerprint(files), (
        "release input files changed since the clean build")
    archives = {name: describe((folder / name).read_bytes()) for name in (KIT, SAMPLES)}
    assert archives == baseline["archives"], "ZIPs do not match the tested candidates"
    programs = baseline["programs"]
    assert set(programs) == set(PROGRAMS)
    assert set(baseline["checker_targets"]) == set(DRIVERS)
    if folder == DIST:
        check_log(baseline["checks"], baseline["sources_sha256"])
    for name, record in programs.items():
        assert len(record["build"]["samples_ms"]) == 5 and len(record["run"]["samples_ms"]) == 21, name
        assert record["text_bytes"] > 0 and record["instances"] > 0, name
        assert ("gc.obj" in record["objects"]) == (name == "cycle"), name
    assert {name + ".json" for name in REPORTS} <= baseline["reports"].keys()
    for name, info in baseline["reports"].items():
        assert Path(name).name == name and name.endswith(".json"), name
        assert describe((folder / name).read_bytes()) == info, name
    required = kit_sources(files)
    with zipfile.ZipFile(folder / KIT) as z:
        names = set(z.namelist())
        assert z.testzip() is None and len({p.casefold() for p in names}) == len(z.namelist())
        assert required.keys() <= names, required.keys() - names
        assert not {p for p in names - required.keys() - {"lite.exe", "README.md", "SHA256SUMS"}
                    if not p.startswith(("llvm/", "licenses/"))}, "unexpected package payload"
        assert {f for f in names if f.lower().endswith(".exe")} == {"lite.exe"}
        assert "llvm/llvmlite/binding/llvmlite.dll" in names
        assert "licenses/rust/COPYRIGHT-library.html" in names
        assert "llvm/llvmlite-0.46.0.dist-info/LICENSE.thirdparty" in names
        assert any(p.startswith("licenses/serde_json-") for p in names)
        assert z.read("SHA256SUMS") == checksum_list(z)
        assert digest(z.read("lite.exe")) == baseline["compiler_sha256"]
        for name, src in sorted(required.items()):
            assert z.read(name) == (ROOT / src).read_bytes(), name
        assert z.read("README.md") == usage()
        assert z.read("examples/batch.lite") == z.read("tests/fixtures/v04/controls/sample.lite")
        assert {f"selfhost/src/cmd/{n}/main.lite" for n in DRIVERS} <= names
        total = links(names, z.read)
    with zipfile.ZipFile(folder / SAMPLES) as z:
        assert sorted(z.namelist()) == sorted(f"{name}.exe" for name in PROGRAMS)
        assert z.testzip() is None
        for name, record in programs.items():
            data = z.read(name + ".exe")
            assert len(data) == record["exe_bytes"] and digest(data) == record["sha256"], name
    return {"version": VERSION, "kit_files": len(names), "links": total,
            "standalone": PROGRAMS, "historic": check_history(), "archives": archives,
            "baseline": describe((folder / "baseline.json").read_bytes()), "reports": baseline["reports"]}


def check_final_docs(files):
    report = f"docs/experiments/v{VERSION}-windows-x64.md"
    for name in ("README.md", "AGENTS.md", "tools/USAGE.md", "docs/README.md", report):
        assert name in files and VERSION in (ROOT / name).read_text(encoding="utf8"), name
    assert VERSION in usage().splitlines()[0].decode(), "old kit README"
    assert report in kit_sources(files), report


def check_copies(result):
    records = DIST / RECORDS
    for name, info in {**result["reports"], "baseline.json": result["baseline"]}.items():
        assert describe((records / name).read_bytes()) == info, name


def main():
    if not __debug__:
        raise RuntimeError("verification requires assertions")
    cli = argparse.ArgumentParser()
    cli.add_argument("--packages", action="store_true")
    args = cli.parse_args()
    files = source_files()
    result = {"repository": check_sources(files)}
    if args.packages:
        check_final_docs(files)
        result["release"] = check_packages(files)
        check_copies(result["release"])
        data = (json.dumps(result, indent=2) + "\n").encode()
        work = ROOT / "target/v05/release"
        work.mkdir(exist_ok=True, parents=True)
        with tempfile.TemporaryDirectory(dir=work) as tmp:
            candidate = Path(tmp) / "delivery.json"
            for folder in (DIST / RECORDS, DIST):
                path = folder / "delivery.json"
                if not path.is_file() or path.read_bytes() != data:
                    candidate.write_bytes(data)
                    candidate.replace(path)
    print(json.dumps(result, ensure_ascii=False))


if __name__ == "__main__":
    main()
