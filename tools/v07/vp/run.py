"""Independent Windows x64 CLI, build, symbols and performance checks."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import platform
import sys
import zipfile

HERE = Path(__file__).resolve().parent
sys.dont_write_bytecode = True
sys.path[:0] = [str(HERE), str(HERE.parents[1])]
from v06_measure.common import (Failure, ROOT, artifacts, describe, execute, file_info,
                                require, run)

BASE = ROOT / "target/v07/VP"
OLD = ("f0fc2e008a704a830c91d7ff44cb5e1b344743d8218255e95b2f6fb86a33287c",
       "bc99eb7bcae4ddfd0e0821f3107be7d207c2f28acd75c08f7cdfbf89dcaf7409")
V2 = ["--json", "--json-version", "2"]
FLAGS = ["--profile", "release", "--optimize", "speed", "--debug", "none",
         "--no-gc", "--locked", "--linker", "lld", "--reproducible", "--why"]


def package(path, digest=None):
    meta = file_info(path)
    require(not digest or meta["sha256"] == digest, f"unrecognized old package {path}")
    with zipfile.ZipFile(path) as archive:
        entries = archive.infolist()
        names = {x.filename.casefold() for x in entries}
        require(entries and len(names) == len(entries), "empty package or duplicate members")
        meta.update(members=len(entries), expanded=sum(x.file_size for x in entries))
    return meta


def streams(row):
    return (row["exit"], Path(row["stdout"]).read_bytes(), Path(row["stderr"]).read_bytes())


def expect(row, code, stdout=b"", stderr=b""):
    wanted = (code, stdout, stderr)
    row["expected"] = [code, stdout.decode(), stderr.decode()]
    if streams(row) != wanted:
        raise Failure(f"command {row['index']} expected {wanted!r}, got {streams(row)!r}",
                      "divergence", 1)


def process_env(folder, tools):
    root = Path(os.environ["ProgramFiles(x86)"])
    vc = root / "Microsoft Visual Studio/18/BuildTools/VC/Tools/MSVC/14.52.37025"
    sdk = root / "Windows Kits/10/Lib/10.0.26100.0"
    lib = ";".join(str(d.resolve(strict=True)) for d in
                   (vc / "lib/x64", sdk / "ucrt/x64", sdk / "um/x64"))
    link = (vc / "bin/Hostx64/x64/link.exe").resolve(strict=True)
    temp = folder / "temp"
    temp.mkdir(parents=True)
    win = Path(os.environ["SystemRoot"])
    return dict(SystemRoot=str(win), PATH=str(win / "System32"), TEMP=str(temp), TMP=str(temp),
                LIB=lib, LITE_LINK=str(link), LITE_TOOLCHAIN=str(tools))


class Suite:
    def __init__(self, base, report, old, binary, tools):
        self.old, self.report = old, report
        self.tag = "old" if old else "candidate"
        self.root = base / self.tag
        self.root.mkdir()
        if old:
            binary = self.root / "bin"
            tools = binary / "toolchain"
            with zipfile.ZipFile(report["old_packages"][0]["path"]) as z:
                for name in z.namelist():
                    if name.startswith("toolchain/") or name in ("lite.exe", "native.exe"):
                        z.extract(name, binary)
        self.exe = binary / "lite.exe"
        self.env = process_env(self.root, tools)
        self.files = [self.exe, binary / "native.exe", Path(self.env["LITE_LINK"]),
                      *(tools / "bin" / name for name in ("opt.exe", "llc.exe", "lld-link.exe")),
                      *(tools / "lib" / name for name in ("lite_rt.lib", "lite_rt_test.lib"))]
        report[self.tag] = dict(env=self.env, files=list(map(file_info, self.files)))
        row = self.call(self.root, [self.exe, "--version"], "version")
        expect(row, 0, b"lite 0.6.0\n" if old else b"lite 0.7.0\n")

    def stable(self):
        require(list(map(file_info, self.files)) == self.report[self.tag]["files"],
                f"{self.tag} tool changed")

    def call(self, cwd, argv, phase, **options):
        # common.run inherits from the caller. Expose only the selected kit to each process.
        original = os.environ.copy()
        try:
            os.environ.clear()
            os.environ.update(self.env)
            return run(self.report, cwd, argv, phase=phase, suite=self.tag, **options)
        finally:
            os.environ.clear()
            os.environ.update(original)

    def cli(self, cwd, args, phase, *, version=True, code=0):
        row = self.call(cwd, [self.exe, *args, *(V2 if version else ["--json"])], phase)
        actual, raw, error = streams(row)
        row["expected_exit"] = code
        require(actual == code and not error and raw.endswith(b"\n"),
                f"command {row['index']} expected {code}, got {actual}, see logs")
        data = json.loads(raw)
        require(data["ok"] is (code == 0) and (not version or data["version"] == 2),
                f"command {row['index']} wrong protocol/status")
        return data, row

    def lock(self, cwd, linker):
        self.cli(cwd, ["toolchain", "lock", "--linker", linker], "lock", version=False)
        path = cwd / "lite.toolchain.lock"
        raw = path.read_bytes()
        self.report.setdefault("locks", []).append(file_info(path))
        key = b"seed=" if self.old else b"lite="
        require(key + file_info(self.exe)["sha256"].encode() in raw.splitlines(),
                "compiler identity absent from lock")
        return raw

    def build(self, cwd, source, flags, phase):
        data, row = self.cli(cwd, ["build", source, *flags], phase)
        require(data["backend"] == ("seed" if self.old else "selfhost")
                and data["publication"] == "published", "wrong backend or unpublished")
        if not self.old:
            require(len(data["outputs"]) == 1 and data["outputs"][0]["output"] == data["output"],
                    "ambiguous target")
            data = data["outputs"][0] | {"backend": data["backend"]}
        cfg = data["configuration" if self.old else "config"]
        require((data["locked"] if self.old else cfg["locked"]) and cfg["no_gc"]
                and cfg["test_runtime"] is ("--test-runtime" in flags)
                and cfg["reproducible"] is ("--reproducible" in flags)
                and all(cfg[key] == flags[flags.index("--" + key) + 1]
                        for key in ("profile", "optimize", "debug", "linker")), "wrong configuration")
        files = artifacts(cwd, data, ["exe", "ir", "object", "map"] +
                          (["pdb"] if cfg["debug"] == "lines" else []))
        row["files"] = {key: file_info(path) for key, path in files.items()}
        if not self.old:
            for key, info in row["files"].items():
                require(info["sha256"] == data["sha256"][key], f"wrong {key} digest")
        return data, files, row


def main(args, base, report):
    report["old_packages"] = [package(ROOT / f"dist/lite{suffix}-0.6.0-windows-x64.zip", digest)
                              for suffix, digest in zip(("", "-samples"), OLD)]
    with zipfile.ZipFile(report["old_packages"][0]["path"]) as z:
        source = z.read("examples/batch.lite")
    require(len(source) == 674 and source == (ROOT / "examples/batch.lite").read_bytes(),
            "batch.lite differs from v0.6.0")
    inputs = [HERE / "run.py", HERE / "bench.py", ROOT / "tools/v06_measure/common.py"]
    if args.mode in ("matrix", "reference"):
        inputs += [HERE / "matrix.py", HERE / "symbols.py", ROOT / "tools/v06_debug.py",
                   ROOT / "tools/v06_measure/images.py", ROOT / "tools/v06_measure/workload.py"]
    report.update(source=describe(source), host_id=hashlib.sha256(platform.node().encode()).hexdigest(),
                  driver={p.name: file_info(p)["sha256"] for p in inputs})
    candidate = None
    if args.bin:
        candidate = Suite(base, report, False, args.bin, args.toolchain)
    old = None if args.mode == "matrix" else Suite(base, report, True, None, None)
    try:
        if args.mode in ("matrix", "reference"):
            from matrix import matrix
            matrix(candidate or old, source)
        else:
            from bench import benchmark
            benchmark(args, base, report, old, candidate, source)
    except Exception as error:
        report["first_difference"] = dict(last_command=len(report["commands"]) - 1, reason=str(error))
        raise
    finally:
        for suite in (old, candidate):
            if suite:
                suite.stable()
        for meta in report["old_packages"] + report.get("packages", []):
            require(file_info(Path(meta["path"]))["sha256"] == meta["sha256"], "package changed")


if __name__ == "__main__":
    sys.stdout.reconfigure(encoding="utf8")
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    modes = parser.add_subparsers(dest="mode", required=True)
    for name in ("baseline", "reference", "matrix", "measure"):
        sub = modes.add_parser(name, allow_abbrev=False)
        options = ["bin", "toolchain"] if name in ("measure", "matrix") else []
        if name == "measure":
            options.extend(["baseline", "kit", "samples"])
        for option in options:
            sub.add_argument("--" + option, required=True, type=lambda s: Path(s).resolve(strict=True))
    args = parser.parse_args()
    args.json = True
    args.bin = getattr(args, "bin", None)
    os.environ["LITE_VERIFY_ROOT"] = str(BASE / args.mode)
    sys.exit(execute(args.mode, args, main))
