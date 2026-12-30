"""Measure the frozen EqualWord test at the actual program.obj boundary."""
from pathlib import Path
import argparse
import re
import sys
from zipfile import ZipFile

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent))
from evidence import Audit, BASE, platform, require, save, load


def test(a):
    import v06_oracle as oracle
    r = a.suite / "runtime"
    counter = HERE / "counter.c"
    a.pin(HERE / "run.py")
    a.pin(counter)
    link, _ = platform()
    cl = link.with_name("cl.exe")
    dump = link.with_name("dumpbin.exe")
    trial = a.work / "counter"
    trial.mkdir()
    rc, _, _ = a.call("counter-build", [cl, "/nologo", "/c", "/std:c11", "/utf-8", "/MT",
                    "/W4", "/WX", "/O2", "/DLITE_TEST", "/I" + str(r), counter], trial)
    require(not rc, "counter compilation")
    obj = trial / "counter.obj"
    a.pin(obj)
    with ZipFile(HERE.parents[3] / "dist/lite-0.6.0-windows-x64.zip") as kit:
        kit.extract("lite.exe", a.work / "old")
    old = a.work / "old/lite.exe"
    a.pin(old, a.release["compiler_sha256"])
    text = (a.suite / "tests/v02/native.rs").read_bytes().split(b'fn a07_hot_view_path_', 1)[1]
    hot = text.split(b'r#"', 1)[1].split(b'"#', 1)[0]
    require(hot.count(b"4096") == 1 and b'v.Equals("let")' in hot, "old fixture changed")
    records = []
    for stage, exe in (("old", old), ("new", a.exe("lite"))):
        for profile in ("legacy", "release"):
            for n in (0, 1, 4096):
                label = f"{stage}-{profile}-{n}"
                folder = a.work / label
                folder.mkdir()
                src = hot.replace(b"4096", str(n).encode())
                file = folder / "hot.lite"
                file.write_bytes(src)
                args = [exe, "build", "hot.lite", "--no-gc", "--test-runtime", "--json"]
                if profile != "legacy":
                    args += ["--json-version", "2", "--profile", "release", "--debug", "none",
                             "--linker", "lld", "--no-cache"]
                rc, out, err = a.call(label + "/build", args, folder)
                doc = load(out)
                require(not rc and doc["ok"] and not err.stat().st_size and file.read_bytes() == src, label)
                program = oracle.inside(folder, doc["output"], legacy=profile == "legacy")
                base = folder / ".lite/hot" if profile == "legacy" else program.parent
                program_obj = base / "program.obj"
                a.pin(program_obj)
                rc, out, err = a.call(label + "/original", [program], folder)
                require(not rc and not out.stat().st_size and err.read_bytes() == b"lite:alloc calls=1 live=0\r\n",
                        label + " original")
                rc, _, _ = a.call(label + "/machine", [dump, "/nologo", "/disasm", "/relocations", program_obj], folder)
                require(not rc, "COFF dump")
                args = [link, "/NOLOGO", "/MACHINE:X64", "/SUBSYSTEM:CONSOLE", "/INCREMENTAL:NO", "/OPT:REF",
                        "/OUT:counted.exe", "/MAP:counted.map", program_obj, obj]
                if b"debug.obj" in (base / "program.map").read_bytes().lower():
                    args.append(a.args.toolchain / "lib/lite_rt_test.lib")
                rc, _, _ = a.call(label + "/relink", args, folder)
                require(not rc and b":core.obj" not in (folder / "counted.map").read_bytes().lower(), label + " relink")
                rc, out, err = a.call(label + "/counted", [folder / "counted.exe"], folder)
                require(not rc and not out.stat().st_size and err.read_bytes().endswith(b"lite:alloc calls=1 live=0\r\n"),
                        label + " counted")
                counters = {k: int(v) for k, v in re.findall(r"(\w+)=(\d+)", err.read_text("ascii"))}
                records.append(dict(label=label, n=n, **counters))
                save(a.work / "measurements.json", records)
    for group in range(0, len(records), 3):
        for row in records[group:group+3]:
            for k in ("inc", "dec", "alloc", "copied", "live", "let_release", "let_retain"):
                require(row[k] == records[group][k], f"{row['label']} unexpected {k} in loop")
    return records


if __name__ == "__main__":
    p = argparse.ArgumentParser()
    p.add_argument("--bin", type=lambda x: Path(x).resolve(), required=True)
    p.add_argument("--toolchain", type=lambda x: Path(x).resolve(), required=True)
    p.add_argument("--archive", type=Path, default=BASE)
    p.set_defaults(mode="hot")
    a = Audit(p.parse_args())
    if a.step("freeze", a.prepare):
        a.step("cost", lambda: test(a))
        a.step("identities", a.recheck)
    sys.exit(a.finish())
