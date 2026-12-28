"""Compare the public scanner alone with the same scanner and JSONL driver."""
import argparse
import ctypes
import json
import os
from pathlib import Path
import re
import shutil
import statistics
import subprocess
import tempfile
import time


class Counters(ctypes.Structure):
    # PROCESS_MEMORY_COUNTERS, in Windows SDK field order.
    _fields_ = [("cb", ctypes.c_uint32), ("faults", ctypes.c_uint32),
                ("peak_working_set", ctypes.c_size_t), ("remaining", ctypes.c_size_t * 7)]


def sample(n):
    line = 'let b = b\'4\'; if (b >= 32 && ok) { Emit($"中{{{b}}} 💡"); } // lex\r\n'.encode()
    return (line * (n // len(line))).ljust(n, b" ")


def execute(exe, data, probe=False):
    env = {**os.environ, "LITE_TEST_COPIES": "1"} if probe else None
    start = time.perf_counter_ns()
    with subprocess.Popen([exe], env=env, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                          stderr=subprocess.PIPE, cwd=exe.parent) as p:
        try:
            out, err = p.communicate(input=data, timeout=90)
        except subprocess.TimeoutExpired:
            p.kill()
            p.communicate()
            raise
        ms = (time.perf_counter_ns() - start) / 1e6
        counters = Counters()
        counters.cb = ctypes.sizeof(counters)
        if not ctypes.windll.psapi.GetProcessMemoryInfo(ctypes.c_void_p(int(p._handle)),
                                                      ctypes.byref(counters), counters.cb):
            raise ctypes.WinError()
        assert counters.peak_working_set
        return p.returncode, out, err, round(ms, 3), counters.peak_working_set


def measure(lite, folder):
    shutil.copyfile(Path(__file__).with_name("scanonly.lite"), folder / "scanonly.lite")
    cases = {}
    for n in (65536, 1048576):
        data = sample(n)
        events = None
        metrics = {}
        for name in ("lexer", "scanonly"):
            exe = folder / (name + ".exe")
            cmd = [lite, "build", name + ".lite", "--no-gc"]
            subprocess.run(cmd + ["--test-runtime"], cwd=folder, check=True, timeout=60)
            status, expected, probe, _, _ = execute(exe, data, probe=True)
            alloc = re.fullmatch(rb"lite:copy bytes=(\d+)\r?\nlite:alloc calls=(\d+) live=0\r?\n", probe)
            assert alloc, probe
            if name == "lexer":
                assert status == 0 and expected.endswith(b"\n")
                events = expected.count(b"\n")
                assert json.loads(expected.rstrip(b"\n").rsplit(b"\n", 1)[1]) == {
                    "kind": "Eof", "start": n, "end": n}
            else:
                # The benchmark driver returns its event count as the Windows
                # process code to make omissions visible without formatting it.
                assert status == events and not expected, (status, events)
            subprocess.run(cmd, cwd=folder, check=True, timeout=60)
            times = []
            peak = []
            for i in range(22):
                code, out, err, ms, working_set = execute(exe, data)
                assert (code, out, err) == (status, expected, b"")
                if i:
                    times.append(ms)
                    peak.append(working_set)
            metrics[name] = {
                "exit": status, "output_bytes": len(expected), "events": events,
                "copied_bytes": int(alloc[1]), "alloc_calls": int(alloc[2]), "live": 0,
                "median_ms": statistics.median(times), "samples_ms": times,
                "peak_working_set_bytes": max(peak),
            }
        cases[str(n)] = metrics
    return cases


if __name__ == "__main__":
    if not __debug__:
        raise RuntimeError("verification requires assertions")
    parser = argparse.ArgumentParser()
    for flag in ("--lite", "--folder", "--out"):
        parser.add_argument(flag, required=True, type=lambda v: Path(v).resolve())
    args = parser.parse_args()
    args.out.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=args.out.parent, prefix="scan-bench-") as directory:
        for name in ("scanner.lite", "lexer.lite"):
            shutil.copyfile(args.folder / name, Path(directory) / name)
        result = measure(args.lite, Path(directory))
    args.out.write_text(json.dumps(result, indent=2) + "\n", encoding="utf8")
