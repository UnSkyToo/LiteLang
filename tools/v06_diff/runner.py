"""Execute only fresh builds. Keep raw captures even for failures and timeouts."""

import hashlib
import json
import os
import re
import subprocess
from collections import Counter
from pathlib import Path
from time import monotonic


def encode(value):
    return (json.dumps(value, ensure_ascii=False, separators=(",", ":")) + "\n").encode()


def save(path, value):
    path.write_bytes(encode(value))


def sha(data):
    return hashlib.sha256(data).hexdigest()


def identity(path):
    with path.open("rb") as stream:
        return {"path": str(path), "sha256": hashlib.file_digest(stream, "sha256").hexdigest()}


class Incomplete(Exception):
    def __init__(self, message, status="failed", code=2):
        super().__init__(message)
        self.status = status
        self.code = code


def require(condition, message):
    if not condition:
        raise Incomplete(message)


class Runner:
    def __init__(self, root, timeout=60):
        self.root = root
        self.timeout = timeout
        self.counts = Counter()
        self.tools = {}
        self.ir = {}

    def tool(self, path):
        key = str(path)
        if key not in self.tools:
            require(path.is_absolute() and path.is_file(), f"missing tool or library: {path}")
            self.tools[key] = identity(path)
        return path

    def compiler(self, side):
        env = "LITE_VERIFY_SEED" if side == "seed" else "LITE_VERIFY_NATIVE"
        path = os.getenv(env)
        require(path, f"{env} must be an absolute executable path")
        exe = self.tool(Path(path))
        if side == "selfhost":
            seed = self.compiler("seed")
            require(not exe.samefile(seed) and
                    self.tools[str(seed)]["sha256"] != self.tools[str(exe)]["sha256"],
                    "candidate and seed are the same compiler")
        return exe

    def command(self, cwd, args, label, *, env=None, program=False):
        argv = list(map(str, args))
        seconds = min(5, self.timeout) if program else self.timeout
        log = cwd.parent if program else cwd
        meta = dict(argv=argv, cwd=str(cwd), timeout_seconds=seconds, stdin="empty")
        start = monotonic()
        with (log / (label + ".out")).open("xb") as out, (log / (label + ".err")).open("xb") as err:
            try:
                proc = subprocess.run(argv, cwd=cwd, stdin=subprocess.DEVNULL, stdout=out,
                                      stderr=err, env=env, timeout=seconds, check=False)
                meta["exit"] = proc.returncode
            except subprocess.TimeoutExpired:
                self.counts["timeouts"] += 1
                meta["timeout"] = True
                raise Incomplete(f"{label} exceeded {seconds}s", "timeout") from None
            finally:
                meta["elapsed_ms"] = round(1000 * (monotonic() - start), 2)
                save(log / (label + ".json"), meta)
        limit = 65536 if program else 16 << 20
        streams = [log / (label + suffix) for suffix in (".out", ".err")]
        require(all(p.stat().st_size <= limit for p in streams), f"{label} capture over limit")
        return proc.returncode, *(p.read_bytes() for p in streams)

    def build(self, folder, side, profile, probe, mir, case, emit=False):
        profile_flags = {"Fast": ["dev"], "O2": ["release"], "Oz": ["release", "--optimize", "size"]}
        args = [self.compiler(side), "build", "main.lite", "--json", "--json-version", "2",
                "--no-cache", "--debug", "none", "--profile", *profile_flags[profile]]
        if case.kind != "roots":
            args.append("--no-gc")
        if probe:
            args.append("--test-runtime")
        if side == "selfhost":
            args.extend(["--mir-opt", mir])
        if emit:
            args.extend(["--emit", "llvm-ir"])
        self.counts[side + "_builds"] += 1
        rc, out, _ = self.command(folder, args, "build")
        report = json.loads(out)
        require(report["version"] == 2 and report["backend"] == side, "wrong build protocol or backend")
        if rc != 0:
            if report.get("status") == "unsupported":
                raise Incomplete("backend capability unavailable", "unsupported")
            if rc == 1 and report["ok"] is False:
                raise Incomplete("valid source rejected", code=1)
            raise Incomplete(f"build failed (exit {rc})")
        require(report["ok"] is True, "unsuccessful build report")
        require((folder / "main.lite").read_bytes() == case.source(), "compiler changed source")
        # GetFinalPathNameByHandleW may preserve the Windows extended prefix
        # on one path only. Compare directory identities after resolving links.
        def local_file(path):
            if not path.is_absolute() or not path.is_file() or not path.stat().st_size:
                return False
            return any(parent.samefile(folder) for parent in path.resolve(strict=True).parents)

        output = Path(report["output"])
        require(local_file(output), "missing or non-local build output")
        if not emit:
            require(output.suffix.lower() == ".exe", "expected executable")
        ir = output if emit else Path(report["artifacts"]["ir"])
        require(local_file(ir), "missing or non-local LLVM IR")
        files = {"output": identity(output), "ir": identity(ir)}
        save(folder / "artifacts.json", files)
        # Hold the input to LLVM fixed while varying LLVM profiles.
        key = (case.source(), side, probe, mir)
        fingerprint = files["ir"]["sha256"]
        require(self.ir.setdefault(key, fingerprint) == fingerprint,
                "LLVM input changed with profile or repetition")
        return output

    def execute(self, folder, exe, n, probe, side, expected):
        log = folder / str(n)
        work = log / "work"
        work.mkdir(parents=True)
        env = {"SystemRoot": os.environ.get("SystemRoot", "")}
        if probe and expected["snapshot"]:
            env["LITE_TEST_LIST"] = "1"
        rc, out, err = self.command(work, [exe, *(["x"] * n)], "run", env=env, program=True)
        self.counts[side + ("_probe" if probe else "_plain")] += 1
        files = {}
        for path in sorted(work.iterdir()):
            require(not path.is_symlink() and path.resolve().parent == work, "unexpected link in output")
            files[path.name] = identity(path)["sha256"] if path.is_file() else "<directory>"
        actual = dict(exit=rc, stdout=out, stderr=err, files=files)
        delta, counters = compare(expected, actual, probe)
        save(log / "observation.json", dict(exit=rc, files=files, counters=counters, difference=delta))
        return actual, delta


def byte_delta(stream, expected, actual):
    index = next((i for i, (x, y) in enumerate(zip(expected, actual)) if x != y),
                 min(len(expected), len(actual)))
    return dict(field=stream, offset=index, expected_hex=expected[index:index+48].hex(),
                actual_hex=actual[index:index+48].hex())


def compare(expected, actual, probe):
    """Compare both streams independently. Never infer ordering across streams."""
    metrics = {}
    stdout = expected["stdout"].encode()
    if actual["stdout"] != stdout:
        return byte_delta("stdout", stdout, actual["stdout"]), metrics
    if actual["exit"] != expected["exit"]:
        return dict(field="exit", expected=expected["exit"], actual=actual["exit"]), metrics
    files = {name: sha(text.encode()) for name, text in expected["files"].items()}
    if files != actual["files"]:
        return dict(field="files", expected=files, actual=actual["files"]), metrics
    err = actual["stderr"]
    if not probe:
        return (byte_delta("stderr", b"", err) if err else None), metrics
    # The Windows runtime writes probe lines through CRT stderr, in text mode.
    prefix = b"".join(f"lite:gc live={n}\r\n".encode() for n in expected["gc"])
    pattern = re.escape(prefix)
    if expected["snapshot"]:
        pattern += rb"lite:list copies=2 retains=(?P<retain>[0-9]+) releases=(?P<release>[0-9]+)\r\n"
    pattern += rb"lite:alloc calls=(?P<calls>[0-9]+) live=0\r\n"
    m = re.fullmatch(pattern, err)
    if not m:
        return dict(field="stderr", expected_pattern=pattern.decode(), actual_hex=err[:160].hex()), metrics
    if expected["snapshot"]:
        # ToList copies the two initialized elements. Both the builder and the
        # independent snapshot must be dropped, in addition to any retained handles.
        metrics.update(retains=int(m["retain"]), releases=int(m["release"]))
        if metrics["releases"] != metrics["retains"] + 2:
            return dict(field="owners", expected=2, actual=metrics["releases"]-metrics["retains"]), metrics
    metrics.update(calls=int(m["calls"]), live=0, gc=expected["gc"])
    return None, metrics
