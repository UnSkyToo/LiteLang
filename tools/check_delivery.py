"""Check source and packaged documentation, including untracked delivery files."""
import argparse
import hashlib
import json
from pathlib import Path
import posixpath
import re
import subprocess
from urllib.parse import unquote, urlsplit
import zipfile

ROOT = Path(__file__).resolve().parents[1]
DIST = ROOT / "dist"
VERSION = "0.4.0"
KIT = DIST / f"lite-{VERSION}-windows-x64.zip"
SAMPLES = DIST / f"lite-samples-{VERSION}-windows-x64.zip"
TEXT = {".md", ".rs", ".lite", ".c", ".h", ".py", ".ps1", ".toml", ".json", ".txt"}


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
    git("diff", "--check")
    git("diff", "--cached", "--check")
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
    return {"files": len(files), "checked_changes": len(files & changed),
            "links": links(files, lambda f: (ROOT / f).read_bytes())}


def check_packages(files):
    required = {p for p in files if (
        p.endswith(".lite") and p.startswith(("selfhost/src/", "examples/", "std/", "tests/fixtures/v03/"))
        or p.startswith("docs/") and p.endswith(".md")
        or p.startswith("docs/experiments/") and p.endswith(".json")
    )} | {"AGENTS.md", "selfhost/lite.toml"}
    with zipfile.ZipFile(KIT) as z:
        names = set(z.namelist())
        assert z.testzip() is None and len(names) == len(z.namelist())
        assert required <= names, required - names
        assert [f for f in names if f.endswith(".exe")] == ["lite.exe"]
        assert "llvm/llvmlite/binding/llvmlite.dll" in names
        for p in sorted(required):
            assert z.read(p) == (ROOT / p).read_bytes(), p
        for p in ("lookup", "report"):
            assert z.read(f"examples/{p}.lite") == (ROOT / f"tests/v04_language/{p}.lite").read_bytes()
        assert z.read("README.md") == (ROOT / "tools/USAGE.md").read_text(
            encoding="utf8").replace("../docs/", "docs/").encode()
        total = links(names, z.read)
    with zipfile.ZipFile(SAMPLES) as z:
        tools = "add player builder cycle lexer parser resolver".split()
        assert sorted(z.namelist()) == sorted(f"{tool}.exe" for tool in tools)
        assert z.testzip() is None
    previous = DIST / "previous-0.3.0.json"
    kept = []
    if previous.exists():
        for item in json.loads(previous.read_text(encoding="utf-8-sig")):
            path = DIST / Path(item["Path"]).name
            # baseline.json is the current run. Its original bytes were
            # archived with the version number at the start of M0.
            if path.name == "baseline.json":
                path = DIST / "baseline-0.3.0.json"
            assert digest(path.read_bytes()).upper() == item["Hash"].upper(), path.name
            kept.append(path.name)
    return {"kit_files": len(names), "links": total, "standalone": tools, "historic": kept,
            "archives": {f.name: {"bytes": f.stat().st_size, "sha256": digest(f.read_bytes())}
                         for f in (KIT, SAMPLES)}}


def main():
    if not __debug__:
        raise RuntimeError("verification requires assertions")
    cli = argparse.ArgumentParser()
    cli.add_argument("--packages", action="store_true")
    args = cli.parse_args()
    files = source_files()
    result = {"repository": check_sources(files)}
    if args.packages:
        result["release"] = check_packages(files)
        (DIST / "delivery.json").write_bytes((json.dumps(result, indent=2) + "\n").encode())
    print(json.dumps(result, ensure_ascii=False))


if __name__ == "__main__":
    main()
