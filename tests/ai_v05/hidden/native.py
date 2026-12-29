"""Native A27 observations, separate from all participant input."""
import json
import os
from pathlib import Path
import re
import shutil
import subprocess

from packets import require, write

HERE = Path(__file__).resolve().parent

# Additional calls in the same process check early exits, repeats and ordering.
HIDDEN = {
    "loop": ("""Dispatch([], 1);
    Dispatch([9], 12);
    Dispatch([4, 4, 8], 31);""", 42, "1/7/20\n1/7/22\n1/12/9\n1/31/4\n1/31/4\n1/31/8\n"),
    "closure": ("""Scan([], 3);
    Scan([-1, 2], 1);
    Scan([2, 0, -2, 3], 2);
    Scan([7, 7, 8, 5], 7);""", 0, "ok/2/3\nok/0/0\nstop/1\nstop/3\nok/3/4\n"),
    "interface": ("""Run([], 0);
    Run([Diagnostic(2)], 0);
    Run([Diagnostic(4), Diagnostic(1)], 2);
    Run([Diagnostic(9), Diagnostic(5), Diagnostic(6)], 2);""", 0,
                  "full\nfull\n1/1\n8\nok\nok\n0/0\nfull\nfull\n0/0\nok\nok\n2/2\n4\n1\nfull\nfull\n2/2\n9\n5\n"),
    "budget": ("""if (Collect([]) != 0) { return 4; }
    if (Collect(["--target", "--count-only", "--", "--count-only", "a b", "a b"]) != 0) { return 5; }
    if (Collect(["--count-only", "--count-only"]) != 2) { return 6; }
    if (Collect(["--project", "p", "雪"]) != 0) { return 7; }""", 0,
               "main.lite\n--target\n--count-only\n--\n--count-only\na b\na b\n--project\np\n雪\n"),
    "pick": ("", 65, ""),
    "undecided": ("", 65, ""),
    "reuse": ("", 42, ""),
    "transfer": ("", 42, ""),
}


def msvc_env():
    if shutil.which("cl.exe") and shutil.which("link.exe"):
        return os.environ
    vswhere = Path(os.environ["ProgramFiles(x86)"]) / "Microsoft Visual Studio/Installer/vswhere.exe"
    vs = subprocess.check_output([vswhere, "-latest", "-products", "*", "-requires",
                                  "Microsoft.VisualStudio.Component.VC.Tools.x86.x64",
                                  "-property", "installationPath", "-utf8"], timeout=15).decode().strip()
    require(vs, "MSVC x64 tools unavailable")
    dev = Path(vs) / "Common7/Tools/VsDevCmd.bat"
    # Only read the three toolchain paths. No participant input reaches cmd.
    command = 'cmd.exe /d /u /c call "%A27_DEV%" -no_logo -arch=x64 >nul && set INCLUDE && set LIB && set PATH'
    raw = subprocess.check_output(command, env=dict(os.environ, A27_DEV=str(dev)), timeout=40)
    env = dict(os.environ)
    for line in raw.decode("utf-16-le").splitlines():
        name, _, value = line.partition("=")
        if name.upper() in {"INCLUDE", "LIB", "PATH"}:
            env[name.upper()] = value
    return env


def storage(build, key, counters, observations):
    env = msvc_env()
    write(build / "storage.c", (HERE / "storage.c").read_bytes())
    for name in ("list.c", "lite.h"):
        write(build / name, (HERE.parents[2] / "runtime" / name).read_bytes())
    for tool, flags in [
        ("cl.exe", "/nologo /std:c11 /utf-8 /W4 /WX /O2 /Gy /MT /DLITE_TEST /c storage.c"),
        ("link.exe", "/nologo /machine:x64 /subsystem:console /opt:ref /opt:icf "
                     "/out:storage.exe program.obj core.obj storage.obj")
    ]:
        exe = shutil.which(tool, path=env["PATH"])
        require(exe, f"missing {tool}")
        command = [exe, *flags.split()]
        p = subprocess.run(command, cwd=build, env=env, capture_output=True, timeout=40)
        if p.returncode:
            raise RuntimeError((command, p.stdout, p.stderr))
    p = launch(build / "storage.exe")
    require(p.returncode == 42 and p.stderr == counters, "instrumentation changed program results")
    data = observations["storage"] = json.loads(p.stdout)
    require(data["separate_messages"] == 1, "AB and CD share storage")
    if key == "reuse":
        require(data["same_buffer"] == 1 and data["first_alias"] == 0, "first buffer not reused")
    else:
        require(data["first_alias"] == data["second_alias"] == 1 and data["copies"] == [0] * 4
                and observations["list_copies"] == 0, "payload copied or storage changed")


def launch(path):
    return subprocess.run([path.resolve()], cwd=path.parent, input=b"", capture_output=True,
                          timeout=5, env=dict(os.environ, LITE_TEST_COPIES="1", LITE_TEST_LIST="1"))


def run(lite, folder, key, source, observations):
    extra, exit_code, expected = HIDDEN[key]
    if extra:
        source = source.replace("int Main()", "int Visible()")
        source += "\nint Main() {\n    let status = Visible();\n    " + extra + "\n    return status;\n}\n"
    write(folder / "main.lite", source)
    p = subprocess.run([lite, "build", "main.lite", "--test-runtime", "--no-gc", "--json"],
                       cwd=folder, capture_output=True, input=b"", timeout=90)
    write(folder / "build.json", p.stdout)
    if p.returncode == 2:
        raise RuntimeError(("native toolchain", p.stdout[:850], p.stderr[:500]))
    require(p.returncode == 0 and not p.stderr, p.stdout.decode()[:750])
    build = json.loads(p.stdout)
    observations["instances"] = build["instances"]
    require(build["requires_gc"] is False, "unexpected GC")
    p = launch(folder / "main.exe")
    write(folder / "stdout.bin", p.stdout)
    write(folder / "stderr.bin", p.stderr)
    observations.update(exit=p.returncode, stdout=p.stdout.decode(), stderr=p.stderr.decode())
    require(p.returncode == exit_code, f"exit {p.returncode}, expected {exit_code}")
    require(p.stdout.replace(b"\r\n", b"\n") == expected.encode(), f"stdout {p.stdout!r}, expected {expected!r}")
    totals = re.fullmatch(rb"lite:copy bytes=(\d+)\r?\nlite:list copies=(\d+) retains=(\d+) releases=(\d+)\r?\n"
                          rb"lite:alloc calls=(\d+) live=0\r?\n", p.stderr)
    require(totals, f"runtime counters or leak: {p.stderr!r}")
    observations.update(zip(("text_bytes", "list_copies", "retains", "releases", "allocations"),
                            map(int, totals.groups())))
    if key in ("transfer", "reuse"):
        storage(folder / ".lite/main", key, p.stderr, observations)
