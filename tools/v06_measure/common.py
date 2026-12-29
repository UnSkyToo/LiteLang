"""Shared process evidence. No discovery of substitute compilers."""
import ctypes
import hashlib
import json
import os
from pathlib import Path
import platform
import subprocess
import sys
import tempfile
import time
import zipfile
from datetime import datetime, timezone

ROOT = Path(__file__).resolve().parents[2]
LOCK = "lite.toolchain.lock"
ENGINES = ("old", "seed", "selfhost")
NEW_FLAGS = ["--locked", "--profile", "release", "--debug", "lines",
             "--json-version", "2"]


class Failure(Exception):
    def __init__(self, reason, status="failed", code=2):
        super().__init__(reason)
        self.status, self.code = status, code


def require(condition, reason):
    if not condition:
        raise Failure(reason)


def describe(data):
    return {"bytes": len(data), "sha256": hashlib.sha256(data).hexdigest()}


def file_info(path):
    with path.open("rb") as stream:
        digest = hashlib.file_digest(stream, "sha256").hexdigest()
    return dict(path=str(path), bytes=path.stat().st_size, sha256=digest)


def save(path, data):
    path.write_bytes((json.dumps(data, ensure_ascii=False, indent=2) + "\n").encode())


def execute(name, args, main):
    root = Path(os.environ.get("LITE_VERIFY_ROOT", ROOT / "target/v06/repro")).resolve()
    report = dict(version=2, operation=name, started=datetime.now(timezone.utc).isoformat(),
                  argv=[sys.executable, "-I", *sys.argv], cwd=os.getcwd(),
                  python=platform.python_version(), host=platform.platform(),
                  processor=platform.processor(), cpus=os.cpu_count(), commands=[])
    path = None
    try:
        root.mkdir(parents=True, exist_ok=True)
        base = Path(tempfile.mkdtemp(prefix=name + "-", dir=root))
        path = base / "report.json"
        report["report"] = str(path)
        main(args, base, report)
        report.update(ok=True, status="passed")
        code = 0
    except Failure as error:
        report.update(ok=False, status=error.status, reason=str(error))
        code = error.code
    except (OSError, ValueError, TypeError, KeyError, IndexError, AttributeError, zipfile.BadZipFile) as error:
        report.update(ok=False, status="failed", reason=str(error))
        code = 2
    if path:
        try:
            save(path, report)
        except OSError as error:
            report.update(ok=False, status="failed", reason=str(error))
            code = 2
    if args.json:
        keys = ("version", "operation", "ok", "status", "reason", "report", "first_difference", "full_matrix")
        print(json.dumps({k: report[k] for k in keys if k in report}))
    else:
        print(report["status"], report.get("reason", ""), path)
    return code


class Counters(ctypes.Structure):
    _fields_ = [("cb", ctypes.c_uint32), ("faults", ctypes.c_uint32),
                ("peak", ctypes.c_size_t), ("rest", ctypes.c_size_t * 7)]


def run(report, cwd, argv, *, stdin=None, probe=False, timeout=600, **labels):
    """Redirect to real files. Hashing, validation and memory queries are outside wall time."""
    logs = Path(report["report"]).parent / "logs"
    logs.mkdir(exist_ok=True)
    index = len(report["commands"])
    out, err = (logs / f"{index:04d}.{ext}" for ext in ("out", "err"))
    row = dict(index=index, cwd=str(cwd), argv=list(map(str, argv)), stdin=str(stdin) if stdin else None,
               stdout=str(out), stderr=str(err), probe=probe, **labels)
    report["commands"].append(row)
    env = os.environ.copy()
    for key in ("LITE_TEST_COPIES", "LITE_TEST_LIST", "LITE_VERIFY_NATIVE", "LITE_VERIFY_SEED",
                "LINK", "_LINK_", "CL", "_CL_"):
        env.pop(key, None)
    if labels.get("engine") == "old":
        # Always use the historical package's own LLVM, even if the host is
        # configured with a different llc for the candidate.
        env.pop("LITE_LLC", None)
        env["LITE_PYTHON"] = sys.executable
    if probe:
        env.update(LITE_TEST_COPIES="1", LITE_TEST_LIST="1")
    with open(stdin or os.devnull, "rb") as source, out.open("xb") as stdout, err.open("xb") as stderr:
        row["utc"] = datetime.now(timezone.utc).isoformat()
        start = time.perf_counter_ns()
        with subprocess.Popen(row["argv"], cwd=cwd, stdin=source, stdout=stdout, stderr=stderr,
                              env=env) as process:
            try:
                process.wait(timeout)
            except subprocess.TimeoutExpired:
                process.kill()
                process.wait()
                raise Failure(f"command {index} timed out", "timeout")
            row.update(exit=process.returncode, wall_ns=time.perf_counter_ns() - start)
            if os.name == "nt":
                mem = Counters()
                mem.cb = ctypes.sizeof(mem)
                if ctypes.windll.psapi.GetProcessMemoryInfo(
                        ctypes.c_void_p(int(process._handle)), ctypes.byref(mem), mem.cb):
                    row["peak_working_set_bytes"] = mem.peak
    return row


def compiler(report, engine, lock=None):
    if engine == "old":
        path = ROOT / "target/v06/seed/lite.exe"
    else:
        key = "LITE_VERIFY_NATIVE" if engine == "selfhost" else "LITE_VERIFY_SEED"
        if engine == "selfhost" and key not in os.environ:
            # dispatch.rs can invoke --repro with only the seed location.
            sibling = Path(os.environ.get("LITE_VERIFY_SEED", "")).parent / "native.exe"
            path = Path(os.environ.get("LITE_NATIVE", sibling))
        else:
            path = Path(os.environ.get(key, ""))
        require(path.is_absolute() and path.is_file(), f"{key} must name an absolute executable")
    identity = file_info(path)
    if engine != "old":
        check_identity(lock, engine, identity["sha256"])
    row = run(report, path.parent, [path, "--version"], engine=engine, phase="version")
    expected = {"old": b"lite 0.5.0", "seed": b"lite 0.6.0", "selfhost": b"native 0.6.0"}
    version = Path(row["stdout"]).read_bytes().strip()
    require(row["exit"] == 0 and not Path(row["stderr"]).read_bytes() and version == expected[engine],
            f"{engine} version: {version!r}")
    report.setdefault("compilers", {})[engine] = dict(identity, version=version.decode())
    return path


def check_identity(raw, engine, digest):
    pairs = [line.split("=", 1) for line in raw.decode().splitlines()]
    values = dict(pairs)
    key = "native" if engine == "selfhost" else "seed"
    require(len(values) == len(pairs) and values.get(key) == digest,
            f"duplicate lock entries or {key} identity mismatch")
    return values


def runtime_path(exe):
    if "LITE_TOOLCHAIN" in os.environ:
        kit = Path(os.environ["LITE_TOOLCHAIN"])
        require(kit.is_absolute(), "LITE_TOOLCHAIN must be absolute")
    else:
        kit = exe.parent / "toolchain"
        if not kit.is_dir() and exe.parent.name in ("debug", "release"):
            kit = exe.parent.parent / "toolchain"
    return kit / "lib/lite_rt.lib"


def materialize(folder, files, reverse=False):
    folder.mkdir(parents=True)
    order = sorted(files, reverse=reverse)
    for name in order:
        path = folder / name
        path.parent.mkdir(exist_ok=True, parents=True)
        path.write_bytes(files[name])
    return order


def result(row, engine):
    raw = Path(row["stdout"]).read_bytes()
    error = Path(row["stderr"]).read_bytes()
    label = f"{engine} command {row['index']}"
    if row["exit"] != 0:
        try:
            status = json.loads(raw).get("status")
        except (ValueError, AttributeError):
            status = None
        status = status if status in ("unsupported", "timeout", "unstable") else "failed"
        raise Failure(f"{label} exited {row['exit']}, inspect stdout/stderr", status,
                      1 if row["exit"] == 1 and status == "failed" else 2)
    data = json.loads(raw)
    require(type(data) is dict and data.get("ok") is True and not error,
            f"{label} missing success or unexpected stderr")
    if engine != "old":
        require(data.get("version") == 2 and data.get("backend") == engine,
                f"{label} wrong protocol or backend")
    return data


def release_config(data, engine, *, probe=False):
    config = data["configuration" if engine == "seed" else "config"]
    locked = data.get("locked") if engine == "seed" else config.get("locked")
    require(config["profile"] == "release" and config["debug"] == "lines"
            and config["test_runtime"] is probe and locked is True
            and config["platform"] == "windows-x64" and config["linker"] == "msvc",
            f"{engine} unexpected release configuration")
    return config


def artifacts(folder, item, required):
    paths = {}
    require(item.get("ok", True) is True and item.get("publication", "published") == "published",
            "unpublished or unsuccessful output")
    for key in required:
        path = Path(item["artifacts"][key])
        # Windows canonical output paths may carry the extended-length prefix.
        # Check the actual resolved ancestor, not a textual path prefix.
        require(path.is_absolute() and any(p.samefile(folder) for p in path.resolve(strict=True).parents)
                and path.is_file() and path.stat().st_size and path.stat().st_nlink == 1,
                f"missing, linked or foreign {key}: {path}")
        paths[key] = path
    require(len(set(paths.values())) == len(paths), "overlapping artifacts")
    if "exe" in paths:
        require(Path(item["output"]) == paths["exe"], "exe/output mismatch")
    return paths
