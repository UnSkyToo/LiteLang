"""Repeat the same six source targets from two independent roots.

Run against the integrated lite.toml or a labelled local driver test project.
This tests scheduling and artifact identity, not a bootstrap certificate.
"""
import argparse
import os
from pathlib import Path
import shutil
import sys
import time

sys.path.insert(0, str(Path(__file__).resolve().parent))
sys.dont_write_bytecode = True
from verify import Trial, digest, save


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("lite", type=Path)
    parser.add_argument("toolchain", type=Path)
    parser.add_argument("project", type=Path)
    parser.add_argument("--lib", default=os.environ.get("LIB"), required=not os.environ.get("LIB"))
    parser.add_argument("--run", default=str(time.time_ns()))
    parser.add_argument("--profile", default="dev", choices=["dev", "release"])
    opt = parser.parse_args()
    if not opt.run.isalnum():
        parser.error("invalid run")
    trial = Trial(opt.lite, opt.toolchain, "six" + opt.run, opt.lib)
    sources = opt.project.resolve().parent
    files = [Path("lite.toml")] + sorted(p.relative_to(sources) for p in (sources / "src").rglob("*.lite") if p.is_file())
    hashes = {str(f): digest(sources / f) for f in files}
    save(trial.root / "sources.json", hashes)
    expected = ["checker", "lexer", "lite", "native", "parser", "resolver"]
    builds = []
    for jobs in (1, 2):
        root = trial.root / ("serial" if jobs == 1 else "并行 reversed")
        root.mkdir()
        for file in files if jobs == 1 else reversed(files):
            dest = root / file
            dest.parent.mkdir(exist_ok=True, parents=True)
            shutil.copyfile(sources / file, dest)
            assert hashes[str(file)] == digest(dest)
        trial.call("lock" + str(jobs), root, [trial.compiler, "toolchain", "lock", "--project",
                                            "lite.toml", "--linker", "lld", "--json"])
        args = ["--project", "lite.toml", "--all-targets", "--jobs", str(jobs),
                "--profile", opt.profile, "--debug", "none", "--linker", "lld", "--no-cache",
                "--no-gc", "--reproducible", "--locked", "--json-version", "2"]
        result = trial.build("build" + str(jobs), root, args)
        assert [o["target"] for o in result["outputs"]] == expected
        assert not (root / ".lite/build/cache.json").exists()
        for row in result["outputs"]:
            assert row["cache"] == "disabled" and not row["config"]["gc"]
            assert [p["stage"] for p in row["commands"]] == ["opt", "llc", "link"]
            assert all(p["exit"] == 0 for p in row["commands"])
        if jobs > 1:
            tasks = result["timings"]["tasks"]
            assert len(tasks) == len(expected) and all(t["reaped"] for t in tasks)
            events = [(t["start_us"], 1) for t in tasks] + [(t["end_us"], -1) for t in tasks]
            live = peak = 0
            for _, delta in sorted(events):
                live += delta
                peak = max(peak, live)
            assert peak == jobs and live == 0
        builds.append(result)
    differences = []
    for left, right in zip(builds[0]["outputs"], builds[1]["outputs"], strict=True):
        for key in ("ir", "object", "exe"):
            if Path(left["artifacts"][key]).read_bytes() != Path(right["artifacts"][key]).read_bytes():
                differences.append((left["target"], key))
    save(trial.root / "differences.json", differences)
    assert not differences, differences
    print("passed", trial.root)


if __name__ == "__main__":
    main()
