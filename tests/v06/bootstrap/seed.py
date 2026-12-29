"""Live seed-only integration control. Does not exercise or certify native.exe."""
import os
from pathlib import Path
import runpy
import shutil
import subprocess
import sys
import tempfile

sys.dont_write_bytecode = True
ROOT = Path(__file__).resolve().parents[3]
bootstrap = runpy.run_path(str(ROOT / "tools/v06_bootstrap.py"))
from v06_bootstrap import corpus, isolation


def main():
    parent = ROOT / "target/v06/isolation"
    parent.mkdir(exist_ok=True, parents=True)
    out = Path(tempfile.mkdtemp(prefix="seed-", dir=parent))
    print(out, flush=True)
    run = bootstrap["Verification"](out, {})
    run.seed.parent.mkdir()
    shutil.copyfile(sys.argv[1] if len(sys.argv) > 1 else ROOT / "target/debug/lite.exe", run.seed)
    os.environ.setdefault("LITE_TOOLCHAIN", str(ROOT / "target/toolchain"))
    command = [run.seed, "toolchain", "lock", "--json"]
    with (out / "lock.json").open("xb") as log:
        subprocess.run(command, cwd=out, check=True, stdout=log)
    lock = (out / isolation.LOCK).read_bytes()
    run.lock = dict(line.split("=", 1) for line in lock.decode().splitlines())
    run.tools = isolation.Tools(out / "tools", run.lock, run.seed)
    files = {Path(isolation.LOCK): lock}
    files[Path("lite.toml")] = (ROOT / "selfhost/lite.toml").read_bytes()
    for path in (corpus.ENTRY, corpus.SCANNER):
        files[path] = (ROOT / "selfhost" / path).read_bytes()
    for mode in bootstrap["PROFILES"]:
        _, _, _, exe = run.build("prepare/" + mode, files, mode, "lexer")
        folder = out / "prepare" / mode
        failures = corpus.run_variants(exe, folder, isolation.clean_env(folder), "original")
        if failures:
            raise ValueError(failures)
        print(mode, run.builds["prepare/" + mode]["opened"], "opens, 10/10")
    run.tools.recheck()
    isolation.save(out / "seed-controls.json", run.builds)


if __name__ == "__main__":
    main()
