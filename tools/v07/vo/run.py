"""Independent Windows CLI replay. The compiler never receives the judge or old answers."""
import argparse
from hashlib import file_digest, sha256
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import tomllib
import traceback
from zipfile import ZipFile

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[2]
OUT = ROOT / "target/v07/VO"
OLD = ROOT / "target/v07/G/baseline/0001/5593cf4.zip"
KIT = ROOT / "dist/lite-0.6.0-windows-x64.zip"
PINS = {
    OLD: "7635a9c0b7527e06ba310341b7d37dc9043b08de08ef58e71bbaa8f9b049b931",
    KIT: "f0fc2e008a704a830c91d7ff44cb5e1b344743d8218255e95b2f6fb86a33287c",
    ROOT / "dist/lite-samples-0.6.0-windows-x64.zip":
        "bc99eb7bcae4ddfd0e0821f3107be7d207c2f28acd75c08f7cdfbf89dcaf7409",
}
TARGETS = ["lexer", "parser", "resolver", "checker", "native"]
V2 = " --json-version 2"


def need(value, reason):
    if not value:
        raise AssertionError(reason)


def digest(path):
    with path.open("rb") as f:
        return file_digest(f, "sha256").hexdigest()


def save(path, obj):
    path.write_bytes((json.dumps(obj, indent=2, ensure_ascii=False, default=str) + "\n").encode())


def load(path):
    return json.loads(path.read_bytes(), object_pairs_hook=unique)


def unique(pairs):
    d = dict(pairs)
    need(len(d) == len(pairs), "duplicate JSON key")
    return d


def inventory(root):
    return {p.relative_to(root).as_posix(): digest(p) for p in sorted(root.rglob("*")) if p.is_file()}


def scripts():
    return {p.name: digest(p) for p in sorted(HERE.glob("*.py"))}


def same(expected, actual, path="$", *, legacy=False):
    """Find the first differing client-visible path. Do not sort arrays or discard extra rows."""
    if type(expected) is not type(actual):
        raise AssertionError(f"{path}: expected {type(expected).__name__}, got {type(actual).__name__}")
    if isinstance(expected, dict):
        for key, value in expected.items():
            need(key in actual, f"{path}.{key} missing")
            same(value, actual[key], f"{path}.{key}", legacy=legacy)
        if not legacy:
            need(expected.keys() == actual.keys(), f"{path}: extra keys {actual.keys()-expected.keys()}")
    elif isinstance(expected, list):
        for i, (left, right) in enumerate(zip(expected, actual)):
            same(left, right, f"{path}[{i}]", legacy=legacy)
        same(len(expected), len(actual), path + ".length")
    elif legacy and expected and path.endswith((".snapshot", ".base_snapshot", ".diagnostic_ref", ".plan_id")):
        need(actual, f"{path}: lost opaque identity")
    elif legacy and path.endswith(".stdlib_version"):
        same("0.7.0", actual, path)
    elif expected != actual:
        raise AssertionError(f"{path}: expected {expected!r}, got {actual!r}")


class Run:
    def __init__(self, args):
        self.args = args
        self.new = args.mode == "candidate"
        parent = OUT / args.mode
        parent.mkdir(exist_ok=True, parents=True)
        self.root = Path(tempfile.mkdtemp(dir=parent, prefix="r-"))
        print(self.root, flush=True)
        self.bin = args.bin.resolve() if self.new else self.root / "kit"
        self.lite = self.bin / "lite.exe"
        self.log = dict(mode=args.mode, argv=[sys.executable, "-I", "-B", *sys.argv],
                        state="incomplete", cases=[], commands=[], pins={}, scripts=scripts())
        self.flush()

    def flush(self):
        save(self.root / "report.json", self.log)

    def prepare(self):
        for path, want in PINS.items():
            same(want, digest(path), str(path))
            self.log["pins"][str(path)] = want
        if self.new:
            self.old = self.args.baseline.resolve(strict=True)
            report = load(self.old / "report.json")
            same("baseline", report["mode"])
            same("passed", report["state"])
            same(self.log["scripts"], report["scripts"])
            self.log["baseline_sha256"] = digest(self.old / "report.json")
            self.old_log = report
            self.reference = {x["id"]: x for x in report["commands"]}
            for row in self.reference.values():
                for stream in ("stdout", "stderr"):
                    same(row[stream], digest(self.old / (row["id"] + "." + stream)), row["id"])
        with ZipFile(OLD) as z, ZipFile(KIT) as kit:
            same(b"5593cf467698a181062b552895796ebcf121ed67", z.comment)
            for name in z.namelist():
                if name.startswith(("tests/v05_queries/", "tests/fixtures/v04/")) or name == "tools/query_trials_v05.py":
                    z.extract(name, self.root / "client")
                if name.startswith("selfhost/") and name.endswith((".lite", ".toml")):
                    same(z.read(name), kit.read(name), name)
                    z.extract(name, self.root / "five")
            self.batch = kit.read("examples/batch.lite")
            same(z.read("examples/batch.lite"), self.batch)
            same(674, len(self.batch))
            if not self.new:
                for name in kit.namelist():
                    if name.startswith(("toolchain/", "std/")) or name in ("lite.exe", "native.exe"):
                        kit.extract(name, self.bin)
        self.tools = self.args.toolchain.resolve() if self.args.toolchain else self.bin / "toolchain"
        need(self.tools.is_dir(), "missing toolchain")
        self.log["toolchain"] = inventory(self.tools)
        self.log["executables"] = {str(p): digest(p) for p in (self.lite, self.bin / "native.exe", Path(sys.executable))}
        if self.new:
            for name in ("lite.exe", "native.exe"):
                old_hash = next(h for p, h in self.old_log["executables"].items() if Path(p).name == name)
                need(digest(self.bin / name) != old_hash, f"old {name} substituted")
            src = self.args.source.resolve(strict=True) / "selfhost"
            dest = self.root / "six/selfhost"
            for path in [src / "lite.toml", *(src / "src").rglob("*.lite")]:
                target = dest / path.relative_to(src)
                target.parent.mkdir(parents=True, exist_ok=True)
                shutil.copyfile(path, target)
        for name in (["five", "six"] if self.new else ["five"]):
            home = self.root / name / "selfhost"
            expected = TARGETS + (["lite"] if name == "six" else [])
            same({t: "cmd." + t for t in expected}, tomllib.loads((home / "lite.toml").read_text("utf-8"))["targets"])
            self.log[name] = inventory(home)
        same(127, sum(f.endswith(".lite") for f in self.log["five"]))
        vc = Path("C:/Program Files (x86)/Microsoft Visual Studio/18/BuildTools/VC/Tools/MSVC/14.52.37025")
        sdk = Path("C:/Program Files (x86)/Windows Kits/10/Lib/10.0.26100.0")
        link = vc / "bin/Hostx64/x64/link.exe"
        tmp = self.root / "tmp"
        tmp.mkdir()
        self.env = {k: os.environ[k] for k in ("SystemRoot", "WINDIR", "ProgramFiles", "ProgramFiles(x86)",
                                               "ProgramData", "ComSpec") if k in os.environ}
        self.env.update(TEMP=str(tmp), TMP=str(tmp), LITE_TOOLCHAIN=str(self.tools), LITE_LINK=str(link),
                        LIB=";".join(map(str, (vc / "lib/x64", sdk / "ucrt/x64", sdk / "um/x64"))),
                        PATH=str(link.parent) + ";" + self.env["SystemRoot"] + r"\System32")
        self.log["env"] = self.env
        self.flush()

    def case(self, name, fn):
        row = dict(case=name, status="incomplete")
        self.log["cases"].append(row)
        self.folder = self.root / name
        self.folder.mkdir()
        self.work = self.folder / "work"
        self.work.mkdir()
        self.n = 0
        try:
            fn(self)
            need(self.n, "no invocations")
            row["status"] = "passed"
        except Exception as error:
            row.update(status="failed", difference=str(error), step=self.n)
            (self.folder / "failure.txt").write_text(traceback.format_exc(), encoding="utf-8")
            self.log.setdefault("first_difference", row)
            print(name, str(error)[:280], flush=True)
        self.flush()

    def write(self, name, content):
        path = self.work / name
        path.parent.mkdir(exist_ok=True, parents=True)
        path.write_bytes(content.encode() if isinstance(content, str) else content)
        return path

    def call(self, cmd, code=0, *, writes=None, exe=None, build=False, compare=False, text=False):
        self.n += 1
        tag = f"{self.folder.name}/{self.n:03}"
        argv = [str(exe or self.lite), *cmd.split()]
        before = inventory(self.work)
        # Store distinct raw inputs once per run, including pre-edit bytes.
        for name, h in before.items():
            copy = self.root / "inputs" / h
            copy.parent.mkdir(exist_ok=True)
            if not copy.exists():
                shutil.copyfile(self.work / name, copy)
        row = dict(id=tag, cwd=self.work, argv=argv, expected=code, before=before, compare=compare)
        self.log["commands"].append(row)
        try:
            timeout = self.args.timeout
            if argv[1:3] in (["verify", "--repro"], ["verify", "--bootstrap"]):
                timeout *= 10
            p = subprocess.run(argv, cwd=self.work, env=self.env, capture_output=True, stdin=subprocess.DEVNULL,
                               timeout=timeout)
        except subprocess.TimeoutExpired as e:
            row["timeout"] = True
            p = subprocess.CompletedProcess(argv, None, e.stdout or b"", e.stderr or b"")
        row.update(exit=p.returncode, after=inventory(self.work))
        for key in ("stdout", "stderr"):
            path = self.root / (tag + "." + key)
            path.write_bytes(getattr(p, key))
            row[key] = digest(path)
        want = dict(before)
        for name, value in (writes or {}).items():
            want[name] = sha256(value).hexdigest()
        if argv[1:3] == ["toolchain", "lock"] and code == 0:
            base = Path(argv[argv.index("--project")+1]).parent if "--project" in argv else Path(".")
            name = (base / "lite.toolchain.lock").as_posix()
            want[name] = digest(self.work / name)
            same(want, row["after"], "files")
        elif build:
            same(want, {k: v for k, v in row["after"].items()
                        if k in want or k.endswith((".lite", ".toml", "lite.toolchain.lock"))}, "inputs")
        else:
            same(want, row["after"], "files")
        same(code, p.returncode, f"{tag} exit")
        if text or exe:
            return p
        same(b"", p.stderr, "stderr")
        need(p.stdout.endswith(b"\n") and b"\r" not in p.stdout and p.stdout.count(b"\n") == 1, "JSON must end in one LF")
        d = json.loads(p.stdout.decode("utf-8"), object_pairs_hook=unique)
        if "--max-bytes" in argv and code != 2:
            need(len(p.stdout) <= int(argv[argv.index("--max-bytes")+1]), "exceeded budget including LF")
        if code == 2:
            need(d.get("diagnostics") and not d.get("ok"), "missing tool diagnostic")
        if "ok" in d:
            same(code == 0, d["ok"], "ok")
        if compare and self.new:
            old = self.reference[tag]
            same(old["argv"][1:], argv[1:], tag)
            same(old["before"], before, tag)
            same(load(self.old / (tag + ".stdout")), d, legacy=True)
        return d

    def finish(self):
        same(self.log["scripts"], scripts(), "judge changed")
        same(self.log["toolchain"], inventory(self.tools), "toolchain changed")
        for path, h in self.log["executables"].items():
            same(h, digest(Path(path)), path)
        self.log["state"] = "failed" if "first_difference" in self.log else "passed"
        self.flush()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("mode", choices=("baseline", "candidate"))
    for flag in ("bin", "source", "baseline", "toolchain"):
        parser.add_argument("--" + flag, type=Path)
    parser.add_argument("--timeout", type=int, default=180)
    args = parser.parse_args()
    if args.mode == "candidate" and not all((args.bin, args.source, args.baseline)):
        parser.error("candidate requires --bin DIR --source ROOT --baseline RUN")
    if args.mode == "baseline" and any((args.bin, args.source, args.baseline, args.toolchain)):
        parser.error("baseline only accepts pinned inputs")
    r = Run(args)
    try:
        r.prepare()
        from cases import suite
        suite(r)
        r.finish()
    except Exception:
        r.log["error"] = traceback.format_exc()
        r.flush()
        raise
    print(r.log["state"], len(r.log["cases"]), "cases,", len(r.log["commands"]), "commands")
    return int(r.log["state"] != "passed")


if __name__ == "__main__":
    sys.path.insert(0, str(HERE))
    sys.modules["run"] = sys.modules[__name__]
    sys.exit(main())
