"""Independent replay of the old link input sets plus the v0.6 site runtime.

Never changes a retained test, its files, IR, maps, or original result.
"""
from pathlib import Path
import argparse
import hashlib
import json
import os
import re
import shutil
import subprocess
import time

ROOT = Path(__file__).resolve().parents[3]


def archive(data):
    assert data.startswith(b"!<arch>\n")
    offset, files = 8, {}
    while offset < len(data):
        hdr = data[offset:offset+60]
        assert hdr[58:] == b"\x60\n"
        size = int(hdr[48:58])
        name = hdr[:16].strip().rstrip(b"/")
        offset += 60
        if name:
            files[name.decode()] = data[offset:offset+size]
        offset += size + size % 2
    return files


def retained(clients, suite, test):
    text = (clients / (suite + ".stdout")).read_text(encoding="utf8")
    block = text.split("---- native::" + test + " stdout ----", 1)[1].split("----", 1)[0]
    path, = re.findall(r"kept (?:failing case|source and output) in (.+)", block)
    result = Path(path).resolve(strict=True)
    assert result.is_relative_to(clients)
    return result


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("client", type=Path)
    parser.add_argument("toolchain", type=Path)
    parser.add_argument("--lib", default=os.environ.get("LIB"), required=not os.environ.get("LIB"))
    parser.add_argument("--run", default=str(time.time_ns()))
    args = parser.parse_args()
    if not args.run.isalnum():
        parser.error("invalid run")
    folder = ROOT / "target/v07/D/relink" / args.run
    folder.mkdir(parents=True)
    lib = (args.toolchain / "lib/lite_rt.lib").read_bytes()
    assert hashlib.sha256(lib).hexdigest() == "8e0e0c156455380fc8058aff32ea5ed094fbea63bc78a227517978941f8de7ae"
    objects = archive(lib)
    linker = (Path(args.lib.split(";")[0]).parents[1] / "bin/Hostx64/x64/link.exe").resolve(strict=True)
    env = {k: os.environ[k] for k in ("SystemRoot", "TEMP", "TMP")}
    env.update(LIB=args.lib, PATH=str(Path(env["SystemRoot"]) / "System32"))
    # These are the unmodified inputs and assertions from v02/native.rs and v03/native.rs.
    cases = [
        ("duo", "v02", "a02_duo_relinks_without_gc_and_private_symbols_do_not_collide", "main",
         ["io.obj"], b"", b"3\n", 0),
        ("bytes", "v02", "a06_all_bytes_match_ascii_and_promote_unsigned_without_io_or_gc", "bytes",
         [], b"", b"", 0),
        ("lexer", "v03", "a12_relink_lexer_without_gc_or_lists", "main",
         ["io.obj"], b"x=42", dict(kind="Eof", start=4, end=4), 4),
        ("parser", "v03", "a12_relink_parser_without_gc", "main",
         ["list.obj", "io.obj"], b"int Main() { return 1; }",
         dict(event="Summary", version=1, status="ok", bytes=24, nodes=7, errors=0, truncated=False), 8),
    ]
    for label, group, test, name, members, stdin, expected, count in cases:
        base = retained(args.client.resolve(), group, test)
        diag = folder / label
        diag.mkdir()
        paths = base / ".lite" / name
        inputs = ["program.obj", "core.obj", *members]
        for obj in inputs:
            shutil.copyfile(paths / obj, diag / obj)
            if obj != "program.obj":
                assert (diag / obj).read_bytes() == objects[obj]
        (diag / "debug.obj").write_bytes(objects["debug.obj"])
        cmd = [str(linker), "/NOLOGO", "/MACHINE:X64", "/SUBSYSTEM:CONSOLE", "/INCREMENTAL:NO",
               "/OPT:REF", "/OUT:relinked.exe", *inputs, "debug.obj"]
        (diag / "link.json").write_text(json.dumps(dict(argv=cmd, retained=str(base))))
        result = subprocess.run(cmd, cwd=diag, env=env, capture_output=True, timeout=60)
        (diag / "link.stdout").write_bytes(result.stdout)
        (diag / "link.stderr").write_bytes(result.stderr)
        assert result.returncode == 0, label
        outputs = []
        for exe in [base / (name + ".exe"), diag / "relinked.exe"]:
            result = subprocess.run([exe], cwd=diag, env=env, capture_output=True, input=stdin, timeout=60)
            (diag / (exe.name + ".stdout")).write_bytes(result.stdout)
            (diag / (exe.name + ".stderr")).write_bytes(result.stderr)
            assert result.returncode == 0 and result.stderr == b"", label
            outputs.append(result.stdout)
        assert outputs[0] == outputs[1]
        if count:
            lines = outputs[0].splitlines()
            assert len(lines) == count and json.loads(lines[-1]) == expected
        else:
            assert outputs[0].replace(b"\r\n", b"\n") == expected
        print(label, "passed with debug.obj")


if __name__ == "__main__":
    main()
