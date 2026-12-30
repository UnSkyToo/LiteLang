"""Inventory the real working tree without staging files or touching history."""
import argparse
import ast
from collections import Counter
import difflib
import json
from pathlib import Path
import subprocess
import sys

ROOT = Path(__file__).resolve().parents[3]
sys.path.insert(0, str(ROOT / "tools"))
import check_delivery as delivery
from release06.integrity import require, describe_file


def git(*args):
    return subprocess.check_output(["git", *map(str, args)], cwd=ROOT)


def inventory(root):
    root.mkdir(parents=True)
    status = git("status", "--short", "--untracked-files=all")
    (root / "status.txt").write_bytes(status)
    (root / "unstaged.diff").write_bytes(git("diff", "--no-ext-diff", "--binary"))
    (root / "staged.diff").write_bytes(git("diff", "--cached", "--no-ext-diff", "--binary"))
    git("diff", "--check")
    git("diff", "--cached", "--check")
    files = delivery.source_files()
    checks = delivery.check_sources(files)
    changes = {}
    fresh = {k for k in git("ls-files", "-o", "--exclude-standard", "-z").decode().split("\0") if k}
    tracked = {k for k in git("diff", "HEAD", "--name-only", "-z").decode().split("\0") if k}
    require(not tracked.intersection(fresh), "ambiguous inventory")
    for path in sorted(tracked | fresh):
        name = ROOT / path
        kind = "new" if path in fresh else ("modified" if name.is_file() else "deleted")
        row = dict(kind=kind)
        changes[path] = row
        if kind == "deleted":
            moved = path.replace("src/semantics/check/mir", "src/backend/mir")
            require(moved != path and moved in fresh, "unexpected deletion " + path)
            row.update(moved=moved, original=delivery.digest(git("show", "HEAD:" + path)))
            continue
        data = name.read_bytes()
        row.update(describe_file(name))
        if name.suffix.lower() in delivery.TEXT | {".cs", ".c", ".rs", ".h"}:
            text = data.decode("utf-8-sig")
            require("\x00" not in text, "embedded NUL " + path)
            require(not any(line.startswith(("<<<<<<< ", ">>>>>>> ")) for line in text.splitlines()), "conflict " + path)
            require(not any(line.rstrip(" \t") != line for line in text.splitlines()), "whitespace " + path)
            row.update(lines=len(text.splitlines()), crlf=data.count(b"\r\n"), bom=data.startswith(b"\xef\xbb\xbf"))
            if name.suffix == ".py":
                ast.parse(text, filename=path)
            if name.suffix == ".json":
                json.loads(text)
            if name.suffix == ".jsonl":
                for line in text.splitlines():
                    json.loads(line)
            if kind == "new":
                old = path.replace("src/backend/mir", "src/semantics/check/mir")
                original = git("show", "HEAD:" + old).decode() if old in tracked else ""
                diff = difflib.unified_diff(original.splitlines(keepends=True), text.splitlines(keepends=True),
                                            old if original else "/dev/null", path)
                with (root / "new-files.diff").open("a", encoding="utf-8", newline="\n") as out:
                    out.writelines(diff)
        else:
            require(name.suffix not in {".dll", ".exe", ".obj", ".lib", ".pdb"}, path)
    raw = {"head": git("rev-parse", "HEAD").decode().strip(), "changed": dict(Counter(x["kind"] for x in changes.values())),
           "files": changes, "checks": checks, "diffs": {p.name: describe_file(p) for p in root.glob("*.diff")}}
    require(git("status", "--short", "--untracked-files=all") == status, "tree changed during review")
    (root / "inventory.json").write_bytes((json.dumps(raw, indent=2, ensure_ascii=False) + "\n").encode())
    print(root, raw["head"], raw["changed"], checks)


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("out", type=Path)
    inventory(parser.parse_args().out.resolve())
