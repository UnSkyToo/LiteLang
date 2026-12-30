"""Exercise the unchanged V rejection oracle, then compare check on the same file."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import subprocess
import sys
import time

sys.dont_write_bytecode = True
ROOT = Path(__file__).resolve().parents[3]
sys.path[:0] = [str(ROOT / "tools/v07/v"), str(ROOT / "tools")]
import checks


class Audit:
    def __init__(self, exe, run):
        self.work = ROOT / "target/v07/D/reject" / run
        self.work.mkdir(parents=True)
        self.compiler = exe.resolve(strict=True)
        self.env = {k: os.environ[k] for k in ("SystemRoot", "TEMP", "TMP")}
        self.env.update(PATH=str(Path(os.environ["SystemRoot"]) / "System32"),
                        LITE_TOOLCHAIN=str(self.work / "missing-toolchain"))
        (self.work / "compiler.sha256").write_text(hashlib.sha256(self.compiler.read_bytes()).hexdigest())

    def exe(self, name):
        assert name == "lite"
        return self.compiler

    def call(self, label, args, cwd):
        dest = self.work / "raw" / label
        dest.mkdir(parents=True)
        argv = list(map(str, args))
        result = subprocess.run(argv, cwd=cwd, env=self.env, capture_output=True, timeout=60)
        (dest / "request.json").write_text(json.dumps(dict(argv=argv, cwd=str(cwd), exit=result.returncode)))
        (dest / "stdout").write_bytes(result.stdout)
        (dest / "stderr").write_bytes(result.stderr)
        return result.returncode, dest / "stdout", dest / "stderr"

    def pair(self, label, folder, selection, args):
        before = {str(p): p.read_bytes() if p.is_file() else None for p in folder.rglob("*")}
        rows = []
        for cmd in ("check", "build"):
            argv = [self.compiler, cmd, *selection, "--no-gc", "--json", "--json-version", "2"]
            if cmd == "build":
                argv += args
            status, out, err = self.call(label + "/" + cmd, argv, folder)
            assert status == 1 and not err.stat().st_size, (label, cmd, status)
            rows.append(json.loads(out.read_bytes()))
        expected, actual = rows
        assert actual["status"] == "source_error" and actual["publication"] == "not_published"
        for item in [actual, *actual.get("outputs", [])]:
            assert not any(item.get(k) for k in ("generation", "manifest", "output", "artifacts",
                                                 "sha256", "phases", "commands", "executor", "timings"))
            assert item["diagnostics"] == expected["diagnostics"]
        assert actual["diagnostics"] == expected["diagnostics"] and actual["diagnostics"], label
        assert before == {str(p): p.read_bytes() if p.is_file() else None for p in folder.rglob("*")}, label


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("lite", type=Path)
    parser.add_argument("--run", default=str(time.time_ns()))
    opt = parser.parse_args()
    if not opt.run.isalnum():
        parser.error("invalid run")
    audit = Audit(opt.lite, opt.run)
    flags = ["--no-cache", "--linker", "lld", "--profile", "dev"]
    for case in checks.load(checks.FIX / "numeric.json")["reject"]:
        name = case[0]
        assert checks.reject(audit, case, "build") == "rejected"
        folder = audit.work / "reject/numeric" / name / "build"
        assert [p.name for p in folder.iterdir()] == ["main.lite"]
        audit.pair("pair/" + name, folder, ["main.lite"], flags)
        print(name, "passed")
    folder = audit.work / "multi"
    for module, text in [("a", "return 42;"), ("b", "let n = 2 - 2; return 1 / n;")]:
        dest = folder / "src" / module
        dest.mkdir(parents=True)
        (dest / "main.lite").write_bytes(f"int Main() {{ {text} }}\n".encode())
    (folder / "lite.toml").write_bytes(b'[project]\nname="reject"\nsource="src"\n[targets]\na="a"\nb="b"\n')
    for jobs in ("1", "2"):
        audit.pair("many-" + jobs, folder, ["--project", "lite.toml", "--all-targets"],
                   flags + ["--jobs", jobs, "--timings"])
    print("passed", audit.work)


if __name__ == "__main__":
    main()
