"""Keep the failing invocation intact and require clean independent rebuilds."""
import argparse
import json
from pathlib import Path
import sys
import tempfile

ROOT = Path(__file__).resolve().parents[3]
sys.path.insert(0, str(ROOT / "tools"))
from release07.archives import digest, environment, require, run, read_json, save, unique

p = argparse.ArgumentParser(allow_abbrev=False)
p.add_argument("failure", type=Path)
p.add_argument("--bin", type=Path, required=True)
p.add_argument("--runs", type=int, default=20)
opt = p.parse_args()
original = opt.failure.resolve(strict=True)
install = opt.bin.resolve(strict=True)
report = read_json(original / "compiler/stdout")
spec = read_json(original / "compiler/command.json")
data = read_json(original.parent / "expected.json")
program = Path(spec["command"][0])
require(program == install / "lite.exe" and spec["exit"] == 2 and report["publication"] == "not_published"
        and report["stage"] == "link" and report["output"] == "" and
        [(t["stage"], t["exit"]) for t in report["commands"]] == [("opt", 0), ("llc", 0), ("link", 0)],
        "not the recorded link-cleanup failure")
require(data["runs"][0]["code"] == 42 and len(data["runs"]) == 1 and data["name"] == "address", "unknown case")
require(not list((original / "build").rglob("*.exe")), "failed generation exposed a program")
parent = ROOT / "target/v07/G/link-replay"
parent.mkdir(parents=True, exist_ok=True)
work = Path(tempfile.mkdtemp(dir=parent))
print(work, flush=True)
items = []
record = dict(compiler=digest(program), original=str(original), first=report["message"],
              old_outputs={f.name: digest(f) for f in (original / "compiler").iterdir() if f.is_file()},
              expected=data, results=items, status="incomplete")
save(work / "report.json", record)
env = environment(work, install)
link = report["toolchain"]["files"]["link"]
require(digest(Path(link["file"])) == link["sha256"], "MSVC changed")
env["LITE_LINK"] = link["file"]
for i in range(opt.runs):
    path = work / str(i)
    inputs = path / "build"
    inputs.mkdir(parents=True)
    for name, sha in data["sources"].items():
        text = (original / "build" / name).read_bytes()
        require(digest(text) == sha, "source replaced")
        (inputs / name).write_bytes(text)
    raw = run(path / "compiler", program, spec["command"][1:], inputs, env)
    product = json.loads(raw, object_pairs_hook=unique)
    app = Path(product["output"])
    require(product["ok"] and product["publication"] == "published" and app.is_relative_to(inputs / ".lite")
            and product["sha256"]["exe"] == digest(app), "unexpected output")
    require(not list((inputs / ".lite").glob("msvc-*")), "unclosed link directory")
    require(not run(path / "execute", app, [], inputs, environment(work), code=42), "wrong output")
    items.append(dict(run=i, sha256=digest(app), code=42, cleanup=product["cleanup"]))
    save(work / "report.json", record)
require(len(items) >= 20, "insufficient trials")
record["status"] = "passed"
save(work / "report.json", record)
print(len(items), "fresh builds passed")
