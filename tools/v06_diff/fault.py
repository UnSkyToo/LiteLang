"""A29. Mutate one predicate in a copy, verify and link *both* copies identically."""

import os
import re
import shutil
from dataclasses import replace
from pathlib import Path

from .model import PROFILES, evaluate
from .runner import compare, identity, require, save, sha


def mutate(ir):
    sites = list(re.finditer(rb"(?m)^\s*%[^=\n]+=\s*icmp (slt) i32 ", ir))
    require(len(sites) == 1, f"expected one signed i32 <, found {len(sites)}")
    offset = sites[0].start(1)
    return ir[:offset] + b"sle" + ir[offset+3:], offset


def assemble(runner, folder, profile, ir, *, probe=True):
    seed = runner.compiler("seed")
    root = seed.parent / "toolchain"
    if not root.is_dir():
        root = seed.parent.parent / "toolchain"
    root = Path(os.getenv("LITE_TOOLCHAIN", root))
    opt = runner.tool(Path(os.getenv("LITE_OPT", root / "bin/opt.exe")))
    llc = runner.tool(Path(os.getenv("LITE_LLC", root / "bin/llc.exe")))
    runtime = runner.tool(root / ("lib/lite_rt_test.lib" if probe else "lib/lite_rt.lib"))
    link = runner.tool(Path(os.getenv("LITE_LINK", shutil.which("link.exe") or "")))
    require(os.getenv("LIB"), "A29 needs the x64 MSVC and SDK LIB paths")
    env = {k: os.environ[k] for k in ("SystemRoot", "TEMP", "TMP", "LIB") if k in os.environ}
    passes = "verify,verify" if profile == "Fast" else f"verify,default<{profile}>,verify"
    folder.mkdir()
    (folder / "program.ll").write_bytes(ir)
    steps = [
        ("verify", "verified.ll", [opt, "-S", f"-passes={passes}", "program.ll", "-o", "verified.ll"]),
        ("coff", "program.obj", [llc, "-filetype=obj", "-mtriple=x86_64-pc-windows-msvc",
                                 "-mcpu=x86-64", "-O=0" if profile == "Fast" else "-O=2",
                                 "verified.ll", "-o", "program.obj"]),
        ("link", "program.exe", [link, "/NOLOGO", "/MACHINE:X64", "/SUBSYSTEM:CONSOLE",
                                 "/STACK:67108864", "/INCREMENTAL:NO", "/OPT:REF", "/OPT:ICF",
                                 "/Brepro", "/OUT:program.exe", "/MAP:program.map",
                                 "program.obj", runtime, "kernel32.lib"]),
    ]
    for label, file, argv in steps:
        rc, _, _ = runner.command(folder, argv, label, env=env)
        require(rc == 0 and (folder / file).stat().st_size, f"{label} failed for {folder}")
    runner.counts["links"] += 1
    save(folder / "artifacts.json", [identity(folder / file) for _, file, _ in steps])
    return folder / "program.exe"


def inject(runner, root, case):
    source = root / "source"
    source.mkdir()
    (source / "main.lite").write_bytes(case.source())
    path = runner.build(source, "seed", "Fast", True, None, case, emit=True)
    clean = path.read_bytes()
    faulty, offset = mutate(clean)
    save(root / "mutation.json", dict(offset=offset, original=sha(clean), changed=sha(faulty),
                                     before="slt", after="sle", source=case.source().index(b" < ")+1))
    first, valid = None, True
    for profile in PROFILES:
        for side, ir in (("control", clean), ("mutant", faulty)):
            folder = root / f"{profile}-{side}"
            exe = assemble(runner, folder, profile, ir)
            for n in case.domain:
                expected = case.expected(n)
                actual, delta = runner.execute(folder, exe, n, True, side, expected)
                if delta is not None and first is None:
                    first = dict(side=side, profile=profile, argc=n, **delta)
                # An unrelated crash, malformed probe, leak or missing line in
                # either arm invalidates the witness even if the first byte differs.
                required = expected if side == "control" else evaluate(replace(case.p, comparison="<="), n)
                valid &= compare(required, actual, True)[0] is None
    require(path.read_bytes() == clean, "published IR changed")
    witness = (valid and 0 in case.domain and 0 in case.p.values and
               case.expected(0)["stdout"] == "sum 0\n" and case.expected(0)["exit"] == 42)
    if not first:
        return dict(status="failed", code=1, witness=False, error="mutation undetected")
    return dict(status="failed", code=1, witness=witness, difference=first,
                extra_visits=case.p.values.count(0) if witness else None,
                signature="extra-visit-zero" if witness else None)
