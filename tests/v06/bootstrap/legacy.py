"""Real v0.5.0 controls, never an A32 candidate. Run from a repo with the old package."""
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile

sys.dont_write_bytecode = True
ROOT = Path(__file__).resolve().parents[3]
sys.path.insert(0, str(ROOT / "tools"))
from v06_bootstrap import corpus


def run():
    root = ROOT / "target/v06/isolation"
    root.mkdir(parents=True, exist_ok=True)
    out = Path(tempfile.mkdtemp(prefix="legacy-", dir=root))
    print(out, flush=True)
    seed = ROOT / "target/v06/seed"
    reference = ROOT / "target/release/lexer-reference.exe"
    project = seed / "selfhost"
    env = dict(os.environ, LITE_PYTHON=sys.executable)

    def build(folder, argv):
        command = [str(seed / "lite.exe"), *map(str, argv), "--no-gc", "--json"]
        result = subprocess.run(command, cwd=folder, env=env, capture_output=True, timeout=180)
        (folder / "cmd.json").write_text(json.dumps(command), encoding="ascii")
        (folder / "stdout").write_bytes(result.stdout)
        (folder / "stderr").write_bytes(result.stderr)
        return result.returncode, result.stdout, result.stderr

    def probe(name, inputs, rejected):
        work = out / name
        work.mkdir()
        for file, data in inputs.items():
            (work / file).write_bytes(data)
        source = Path(next(iter(inputs)))
        return (*build(work, ["check" if rejected else "build", source]),
                None if rejected else work / source.with_suffix(".exe"))

    for change in ("original", "arrow", "restore", "held", "invalid"):
        work = out / change
        work.mkdir()
        for src in [project / "lite.toml", *(project / "src").rglob("*.lite")]:
            dest = work / src.relative_to(project)
            dest.parent.mkdir(parents=True, exist_ok=True)
            data = src.read_bytes()
            if src == project / corpus.SCANNER and change not in ("original", "restore"):
                data = corpus.mutate(data, change)
            dest.write_bytes(data)
        code, raw, err = build(work, ["build", "--project", "lite.toml", "--target", "lexer"])
        exe = work / ".lite/lexer/lexer.exe"
        if change == "invalid":
            if code != 1 or exe.exists():
                raise ValueError((code, raw[:512], err))
            print(change, raw[:512], flush=True)
        else:
            if code or not exe.exists():
                raise ValueError((code, raw[:512], err))
            failures = corpus.run_variants(exe, work, {}, change)
            if failures:
                raise ValueError(failures)
            print(change, "10/10", flush=True)
    summary = corpus.run_suite(out / "original/.lite/lexer/lexer.exe", reference, project,
                               seed / "std", out, {}, probe)
    print(summary)
    return int(bool(summary["failures"]))


if __name__ == "__main__":
    sys.exit(run())
