"""Run external judges, one retained directory per invocation and per sealed builder."""
import argparse
import ctypes
import json
from pathlib import Path
import os
import subprocess
import sys
import tempfile
import time
from zipfile import ZipFile

sys.path.insert(0, str(Path(__file__).resolve().parent))
from archives import ROOT, VERSION, digest, read_json, require, save, verify_stage

WORK = ROOT / "target/v07"
V = ("controls", "history", "protocol", "language", "abi", "maintenance",
     "numeric", "diff", "variant", "clients", "equivalent", "old-clients", "baseline", "smoke")
MODES = V + ("public", "vo", "vx", "matrix", "driver", "reject", "core", "qc", "ef", "paths", "hand")


def wait_for_capacity(mode):
    """Wait before launching another large judge on a shared Windows machine.

    This never changes any compiler options, limits or timeout once launched.
    """
    if sys.platform != "win32":
        return
    class Memory(ctypes.Structure):
        _fields_ = [("size", ctypes.c_uint32), ("load", ctypes.c_uint32),
                    ("physical", ctypes.c_uint64), ("available", ctypes.c_uint64),
                    ("commit", ctypes.c_uint64), ("remaining", ctypes.c_uint64),
                    ("virtual", ctypes.c_uint64), ("address", ctypes.c_uint64),
                    ("extended", ctypes.c_uint64)]
    usage = Memory()
    usage.size = ctypes.sizeof(usage)
    threshold = 1600 if mode in ("clients", "equivalent", "history", "protocol", "core") else 950
    while True:
        if not ctypes.windll.kernel32.GlobalMemoryStatusEx(ctypes.byref(usage)):
            raise ctypes.WinError()
        if usage.remaining >= threshold * 1024 * 1024:
            break
        time.sleep(10)


def validate(chain, stage, modes, ref, old, raw=None, oracle=None):
    source = digest(chain / "input.json")
    base = chain / stage
    previous = {"C1": None, "C2": chain / "C1", "C3": chain / "C2"}[stage]
    record = verify_stage(base, stage, source, previous)
    receipt = digest(base / "record.json")
    install = base / "install"
    kit = install / "toolchain"
    lite = install / "lite.exe"
    src = chain / "S"
    tools = ROOT / "tools/v07"
    controls = WORK / "G/judges" / chain.name / stage
    controls.mkdir(parents=True, exist_ok=True)
    results = {}
    for mode in modes:
        wait_for_capacity(mode)
        run = Path(tempfile.mkdtemp(dir=controls, prefix=mode + "-"))
        print(run, flush=True)
        data = dict(mode=mode, source=source, stage=stage, version=VERSION, receipt=receipt,
                    compiler=digest(lite), status="incomplete")
        args = [sys.executable, "-I", "-B"]
        if mode in V:
            runner = oracle or (tools / "v")
            if oracle:
                require(runner.parent == WORK and runner.name.startswith("G-oracle-"), "unexpected validation root")
                data["oracle"] = {p.name: digest(p) for p in sorted(runner.iterdir()) if p.is_file()}
            args += [runner / "run.py", mode, "--reference", ref, "--toolchain", kit]
            if mode not in ("baseline", "controls", "old-clients"):
                args += ["--bin", install, "--source", src]
            if mode == "equivalent":
                require(raw and raw.is_dir(), "need raw 269-client results for independent comparison")
                args += ["--raw", raw]
        elif mode == "hand":
            args += [Path(__file__).with_name("hand.py").resolve(), chain, stage]
        elif mode == "public":
            args += [tools / "g/smoke.py", "--bin", install, "--source", src]
        elif mode == "vo":
            args += [tools / "vo/run.py", "candidate", "--bin", install, "--source", src, "--baseline", old]
        elif mode == "vx":
            args += [tools / "vx/run.py", "all", "--bin", install, "--source", src, "--toolchain", kit]
        elif mode == "matrix":
            args += [tools / "vp/run.py", "matrix", "--bin", install, "--toolchain", kit]
        elif mode == "driver":
            args += [tools / "d/verify.py", lite, kit]
        elif mode == "reject":
            args += [tools / "d/reject.py", lite]
        elif mode == "paths":
            args += [tools / "d/longpaths.py", lite, kit]
        elif mode == "core":
            # A12 deliberately invokes the historical reference. Never install
            # that program in the actual bootstrap directory.
            archive = ROOT / "dist/lite-0.6.0-windows-x64.zip"
            require(digest(archive) == read_json(chain / "input.json")["previous"]["kit"], "wrong reference kit")
            with ZipFile(archive) as old_kit:
                old_kit.extractall(run / "reference")
            args += [tools / "c/run.py", "--host", src / "selfhost", "--c0", run / "reference"]
        elif mode == "qc":
            # Only the old CLI contract uses this independent historical program.
            archive = ROOT / "dist/lite-0.6.0-windows-x64.zip"
            require(digest(archive) == read_json(chain / "input.json")["previous"]["kit"], "wrong old kit")
            with ZipFile(archive) as old_kit:
                old_kit.extract("lite.exe", run)
            args += [tools / "qc/verify.py", lite, "--reference", run / "lite.exe",
                     "--project", src / "selfhost/lite.toml", "--queries"]
        elif mode == "ef":
            args += [tools / "ef/verify.py", lite, "--native", install / "native.exe", "--out", run / "proof"]
        else:
            raise ValueError(mode)

        env = dict(os.environ, PYTHONUTF8="1", CARGO_BUILD_JOBS="2", RUST_TEST_THREADS="2", CARGO_NET_OFFLINE="true")
        env["LIB"] = read_json(base / "log/prepare/command.json")["env"]["LIB"]
        for key in ("LITE_LLC", "LITE_NATIVE", "LITE_TOOLCHAIN", "LITE_OPT", "LITE_LLD", "LITE_LINK"):
            env.pop(key, None)
        data.update(command=list(map(str, args)), judge=digest(Path(args[3])), start_ns=time.time_ns())
        report = run / "record.json"
        save(report, data)
        try:
            require(digest(base / "record.json") == receipt, "stage receipt drift")
            with (run / "stdout").open("xb") as stdout, (run / "stderr").open("xb") as stderr:
                p = subprocess.run(args, cwd=ROOT, env=env, stdout=stdout, stderr=stderr, stdin=subprocess.DEVNULL,
                                   timeout=10800)
            data.update(exit=p.returncode, stdout=digest(run / "stdout"), stderr=digest(run / "stderr"))
            first = (run / "stdout").read_text(encoding="utf-8", errors="replace").splitlines()
            if first:
                line = first[0].strip()
                evidence = None
                if line.startswith("{"):
                    meta = json.loads(line)
                    if meta.get("report"):
                        evidence = Path(meta["report"])
                elif line and len(line) < 260 and Path(line).is_absolute() and Path(line).is_dir():
                    folder = Path(line)
                    if mode == "clients":
                        raw = folder
                    evidence = next((folder / f for f in ("report.json", "result.json", "summary.json", "inputs.json")
                                     if (folder / f).is_file()), None)
                if evidence:
                    data["report"] = str(evidence.resolve().relative_to(ROOT).as_posix())
                    data["report_sha256"] = digest(evidence)
            if mode == "ef":
                proof = run / "proof"
                data["proof"] = {p.relative_to(ROOT).as_posix(): digest(p) for p in proof.glob("*.json")}
            if mode == "clients" and raw and (raw / "clients.json").is_file():
                listing = read_json(raw / "clients.json")
                data["client_counts"] = listing["counts"]
            for name, sha in record["install"].items():
                require(digest(install / name) == sha, f"installation drift {name}")
            require(digest(Path(args[3])) == data["judge"], "test driver changed")
            require(p.returncode == 0, f"{mode} exit {p.returncode}, see {run}")
            if mode in V:
                obj = read_json(ROOT / data["report"])
                require(obj["status"] == "passed" and all(s["status"] == "passed" for s in obj["steps"]), mode)
            if mode == "vx":
                detail = read_json(ROOT / data["report"])
                require(not any(s.get("status") == "failed" for s in detail.get("steps", [])), "experiment failure")
            data["status"] = "passed"
        except Exception as error:
            data.update(status="failed", difference=str(error))
        finally:
            data["end_ns"] = time.time_ns()
            save(report, data)
            results[mode] = data["status"]
            print(stage, mode, data["status"], data.get("report", ""), data.get("difference", ""), flush=True)
    return results


if __name__ == "__main__":
    sys.stdout.reconfigure(encoding="utf8")
    parser = argparse.ArgumentParser(allow_abbrev=False)
    parser.add_argument("chain", type=Path)
    parser.add_argument("stage", choices=("C1", "C2", "C3"))
    parser.add_argument("modes", nargs="+", choices=MODES)
    parser.add_argument("--reference", type=Path, required=True)
    parser.add_argument("--baseline", type=Path)
    parser.add_argument("--raw", type=Path)
    parser.add_argument("--oracle", type=Path, help="exact, separately pinned snapshot of the validation scripts")
    opt = parser.parse_args()
    require(len(set(opt.modes)) == len(opt.modes), "repeated suite name")
    outcomes = validate(opt.chain.resolve(strict=True), opt.stage, opt.modes,
                        opt.reference.resolve(strict=True), opt.baseline, opt.raw, opt.oracle.resolve(strict=True) if opt.oracle else None)
    sys.exit(int(any(status != "passed" for status in outcomes.values())))
