"""Verify the pinned empty directory operation. Only fresh test-owned paths are used."""
import argparse
import ctypes as c
from ctypes import wintypes as w
import hashlib
import json
from pathlib import Path
import subprocess
import tempfile
import threading
import time

ROOT = Path(__file__).resolve().parents[3]
kernel = c.WinDLL("kernel32", use_last_error=True)
kernel.CreateFileW.argtypes = [w.LPCWSTR, w.DWORD, w.DWORD, c.c_void_p, w.DWORD, w.DWORD, w.HANDLE]
kernel.CreateFileW.restype = w.HANDLE
kernel.GetFileInformationByHandleEx.argtypes = [w.HANDLE, c.c_int, w.LPVOID, w.DWORD]
kernel.CloseHandle.argtypes = [w.HANDLE]


def identity(folder):
    h = kernel.CreateFileW(str(folder), 128, 7, None, 3, 0x02200000, None)
    assert h != w.HANDLE(-1).value
    try:
        buf = c.create_string_buffer(24)
        assert kernel.GetFileInformationByHandleEx(h, 18, buf, len(buf))
        return buf.raw.hex()
    finally:
        assert kernel.CloseHandle(h)


def review(exe, work):
    records = []
    report = dict(tool=str(exe), sha256=hashlib.sha256(exe.read_bytes()).hexdigest(), cases=records)
    save = lambda: (work / "result.json").write_bytes((json.dumps(report, indent=2) + "\n").encode())

    def example(case, number, wanted):
        base = work / (case + "-" + str(number))
        base.mkdir()
        name = "msvc-" + f"{number:032x}"
        folder = base / name
        folder.mkdir()
        token = identity(folder)
        worker = None
        if case in ("arrived", "late"):
            child = folder / "owned"
            child.write_bytes(b"content must survive")
            if case == "late":
                # A previously held child leaves the directory after the
                # first attempt. The helper may never touch its bytes.
                worker = threading.Timer(.08, child.rename, args=(base / "retained",))
                worker.start()
        elif case == "swapped":
            folder.rename(base / "original")
            folder.mkdir()
            assert token != identity(folder)
        elif case == "wrong-name":
            folder.rename(base / "other")
            name = "other"
        elif case == "traversal":
            name = ".\\" + name
        elif case == "wrong-id":
            token = "0" * 48
        start = time.monotonic()
        cmd = [str(exe), "--finish-msvc", name, token]
        run = subprocess.run(cmd, capture_output=True, cwd=base, timeout=10)
        if worker:
            worker.join()
        records.append(dict(case=case, cwd=str(base), argv=cmd, exit=run.returncode,
                            ms=round((time.monotonic()-start)*1000), expected=wanted))
        save()
        assert run.returncode == wanted and not run.stdout and not run.stderr, records[-1]
        assert (base / name).exists() == bool(wanted)
        if case == "arrived":
            assert child.read_bytes() == b"content must survive"
        if case == "late":
            assert (base / "retained").read_bytes() == b"content must survive"
        if case == "swapped":
            assert identity(base / "original") == token

    for i in range(5):
        for mode in ("wrong-id", "swapped", "traversal", "wrong-name", "arrived", "empty", "late"):
            example(mode, i, 0 if mode in ("empty", "late") else 2)
    report.update(status="passed")
    save()
    print(len(records), "controls passed")


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("exe", type=Path)
    args = parser.parse_args()
    out = ROOT / "target/v07/G/cleanup"
    out.mkdir(parents=True, exist_ok=True)
    folder = Path(tempfile.mkdtemp(dir=out))
    print(folder, flush=True)
    review(args.exe.resolve(strict=True), folder)
