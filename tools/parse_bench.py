"""Windows x64 parser baseline. Run with Python 3.11 -I against an unpacked kit."""

import argparse
import ctypes
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import statistics
import subprocess
import tempfile
import time


RUNS = 21
DRIVERS = ("parser", "parseonly")
SMALL = b"int Main() { return 1; }"
MISSING = b"int Main() { return 1 + ; }"


def sample(size):
    # A generated diagnostic catalog. Keep both expression-heavy functions
    # and real string payloads, including escapes, non-ASCII and CRLF.
    header = (
        "\ufeffT Lookup<T>(ListView<T> values, int index, T fallback) {\r\n"
        "    return values.TryGet(index) ?? fallback;\r\n"
        "}\r\n"
    )
    messages = (
        r"缺少初始化表达式。请在等号后指定初始值，再继续检查后面的声明。",
        r"Expected a closing \"}\" after the last statement.\nCheck the matching opening brace.",
        r"此处的列表视图仍在使用。请在遍历结束后再向构建器追加元素。💡",
        r"Cannot open the imported module. Check the module name and the source directory.",
    )
    data = bytearray(header.encode())
    page = 0
    while True:
        entries = ",\r\n".join(
            f'        "D{page:04}{i:02} {messages[i % len(messages)]}"' for i in range(16)
        )
        function = (
            f"\r\nstring Describe{page:04}(int code, string file, int line) {{\r\n"
            f"    let messages = [\r\n{entries}\r\n    ];\r\n"
            f"    let index = code - 100 * {page};\r\n"
            "    let text = Lookup<string>(messages[..], index, messages[^1]);\r\n"
            '    if (line < 1) { return text; }\r\n'
            '    return $"{file}:{line} {text}";\r\n'
            "}\r\n"
        ).encode()
        if len(data) + len(function) > size:
            break
        data.extend(function)
        page += 1
    assert page > 0
    return bytes(data).ljust(size, b" ")


def check_events(stream, source):
    # Verify the instrumented stream once. All timed outputs must have the
    # same length and digest. Keep only the current JSON line in memory.
    pending, nodes, errors = 1, 0, 0
    broken = source == MISSING
    for number, line in enumerate(stream, 1):
        assert number <= 200_000, "too many parser events"
        assert line.endswith(b"\n") and b"\r" not in line
        event = json.loads(line.decode("utf-8"))
        if event["event"] == "Summary":
            assert pending == 0 and errors == int(broken) and not stream.read(1), event
            assert event == dict(event="Summary", version=1, status="error" if broken else "ok",
                                 bytes=len(source), nodes=nodes, errors=errors, truncated=False), event
            if source in (SMALL, MISSING):
                assert nodes == (9 if broken else 7), nodes
            return nodes, errors
        start, end = event["start"], event["end"]
        assert type(start) is type(end) is int and 0 <= start <= end <= len(source), event
        for offset in (start, end):
            assert offset == len(source) or source[offset] & 0xC0 != 0x80, event
        if event["event"] == "Diagnostic":
            assert broken and not pending and event == dict(
                event="Diagnostic", code="E0005", start=24, end=25, expected=["expression"],
                found=";", recovery="error_node"), event
            errors += 1
            continue
        assert event["event"] == "Node" and pending > 0, event
        assert type(event["children"]) is int and event["children"] >= 0, event
        if not nodes:
            assert (event["kind"], event["role"], start, end) == ("File", "root", 0, len(source))
            assert event["children"] > 0
            if source.startswith(b"\xef\xbb\xbfT Lookup<T>"):
                assert event["children"] == 1 + source.count(b"\r\nstring Describe"), event
        elif event["kind"] == "Name":
            assert event["text"].encode() in source[start:end], event
        elif event["kind"].startswith("Error"):
            assert broken and event == dict(event="Node", kind="ErrorExpr", code="E0005",
                                            role="right", start=24, end=24, children=0), event
        pending += event["children"] - 1
        nodes += 1
    raise AssertionError("missing parser Summary")


class Counters(ctypes.Structure):
    # PROCESS_MEMORY_COUNTERS from psapi.h
    _fields_ = [("cb", ctypes.c_uint32), ("faults", ctypes.c_uint32),
                ("peak_working_set", ctypes.c_size_t), ("remaining", ctypes.c_size_t * 7)]


def launch(exe, stdin, stdout, probe):
    stdin.seek(0)
    stdout.seek(0)
    stdout.truncate()
    env = {"SystemRoot": os.environ["SystemRoot"]}
    if probe:
        env["LITE_TEST_COPIES"] = "1"
    start = time.perf_counter_ns()
    with subprocess.Popen([exe], cwd=exe.parent, stdin=stdin, stdout=stdout,
                          stderr=subprocess.PIPE, env=env) as p:
        try:
            _, err = p.communicate(timeout=90)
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
    size = stdout.seek(0, os.SEEK_END)
    assert size <= 32 * 1024 * 1024, "parser output exceeds 32 MiB"
    stdout.seek(0)
    digest = hashlib.file_digest(stdout, "sha256").hexdigest()
    stdout.seek(0)
    return (p.returncode, size, digest), err, round(ms, 3), counters.peak_working_set


def measure_case(work, source, probe):
    # Reuse the same redirects for both drivers. Preparation and validation
    # happen outside the timed interval, keeping just one run's stdout.
    report = {"input_bytes": len(source), "input_sha256": hashlib.sha256(source).hexdigest()}
    with tempfile.TemporaryFile(dir=work) as stdin, tempfile.TemporaryFile(dir=work) as stdout:
        stdin.write(source)
        expected = {}
        for driver in DRIVERS:
            result, err, _, _ = launch(probe / (driver + ".exe"), stdin, stdout, True)
            expected[driver] = result
            code, size, digest = result
            counts = re.fullmatch(rb"lite:copy bytes=(\d+)\r?\nlite:alloc calls=(\d+) live=0\r?\n", err)
            assert counts, (driver, code, err)
            report[driver] = {
                "exit": code, "output_bytes": size, "output_sha256": digest,
                "copied_bytes": int(counts[1]), "alloc_calls": int(counts[2]), "live": 0,
                "samples_ms": [], "peak_working_set_samples_bytes": [],
            }
            if driver == "parser":
                nodes, errors = check_events(stdout, source)
                assert code == int(source == MISSING), code
                report[driver].update(nodes=nodes, errors=errors)
            else:
                # StoredCount includes superseded nodes from e.g. grouping.
                errors, stored = divmod(code, 1 << 24)
                events = report["parser"]
                assert not size and errors == events["errors"] and stored >= events["nodes"], code
                report[driver].update(stored_nodes=stored, errors=errors)

        # Alternate which driver goes first to distribute changes in host load.
        for i in range(RUNS + 1):
            for driver in (DRIVERS if i % 2 == 0 else reversed(DRIVERS)):
                actual, err, ms, peak = launch(work / (driver + ".exe"), stdin, stdout, False)
                assert actual == expected[driver] and not err, (driver, i, actual, expected[driver], err)
                if i:
                    report[driver]["samples_ms"].append(ms)
                    report[driver]["peak_working_set_samples_bytes"].append(peak)
    for driver in DRIVERS:
        metrics = report[driver]
        metrics["median_ms"] = statistics.median(metrics["samples_ms"])
        metrics["peak_working_set_bytes"] = max(metrics["peak_working_set_samples_bytes"])
    return report


def dependencies(exe):
    # As in verify.ps1, support a plain PowerShell session outside DevShell.
    tool = shutil.which("dumpbin.exe")
    if not tool:
        locator = Path(os.environ["ProgramFiles(x86)"]) / "Microsoft Visual Studio/Installer/vswhere.exe"
        paths = subprocess.check_output([locator, "-utf8", "-latest", "-products", "*", "-find",
                                         r"VC\Tools\MSVC\**\bin\Hostx64\x64\dumpbin.exe"], timeout=30)
        if not paths.strip():
            raise FileNotFoundError("MSVC x64 dumpbin.exe not found")
        tool = paths.decode("utf-8-sig").splitlines()[0]
    output = subprocess.check_output([tool, "/dependents", exe], timeout=30)
    imports = re.findall(rb"(?im)^\s*([\w.-]+\.dll)\s*$", output)
    assert imports, output
    return [name.decode() for name in imports]


def measure(lite, folder, output_dir):
    version = subprocess.check_output([lite, "--version"], timeout=30).decode().strip()
    # Exclude benchmark drivers copied into the kit by earlier measurements.
    sources = {p.name: p.read_bytes() for p in sorted(folder.glob("*.lite"))
               if p.is_file() and p.name not in ("scanonly.lite", "parseonly.lite")}
    inputs = {"small": SMALL, "missing-right": MISSING}
    inputs.update({"selfhost/" + name: data for name, data in sources.items()})
    inputs.update({str(size): sample(size) for size in (65536, 1048576)})
    cases, programs = {}, {}
    with tempfile.TemporaryDirectory(dir=output_dir, prefix="parse-bench-") as directory:
        probe, native = Path(directory) / "probe", Path(directory) / "native"
        for work in (probe, native):
            work.mkdir()
            for name, data in sources.items():
                (work / name).write_bytes(data)
            shutil.copyfile(Path(__file__).with_name("parseonly.lite"), work / "parseonly.lite")
            for driver in DRIVERS:
                cmd = [lite, "build", driver + ".lite", "--no-gc"]
                if work == probe:
                    cmd.append("--test-runtime")
                subprocess.run(cmd, cwd=work, check=True, timeout=180)
                exe = work / (driver + ".exe")
                if work == native:
                    programs[driver] = {"exe_bytes": exe.stat().st_size, "imports": dependencies(exe)}
        for name, source in inputs.items():
            try:
                cases[name] = measure_case(native, source, probe)
            except Exception as e:
                e.add_note(f"Input: {name}")
                raise
    return {
        "compiler": version,
        "timing": "Launch through exit, redirected files, one warm-up per driver, alternating order, no probes",
        "parseonly_exit": "stored_nodes + 16777216 * errors",
        "programs": programs, "cases": cases,
    }


if __name__ == "__main__":
    if not __debug__:
        raise RuntimeError("verification requires assertions")
    parser = argparse.ArgumentParser()
    for flag in ("--lite", "--folder", "--out"):
        parser.add_argument(flag, required=True, type=lambda value: Path(value).resolve())
    args = parser.parse_args()
    args.out.parent.mkdir(parents=True, exist_ok=True)
    result = measure(args.lite, args.folder, args.out.parent)
    args.out.write_text(json.dumps(result, indent=2) + "\n", encoding="utf-8")
