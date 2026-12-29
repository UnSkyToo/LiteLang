"""Independent single-target driver checks. Run from a configured x64 shell.

The seed only provisions locks. Each build, query, tool choice, diagnostic
and publication decision under test runs in native.exe. Preserve inputs,
argv, stdout and stderr even on the first unexpected result.
"""
import argparse
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import time

ROOT = Path(__file__).resolve().parents[1]


def require(condition, message):
    if not condition:
        raise AssertionError(message)


def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def save(path, data):
    path.write_text(json.dumps(data, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")


class Suite:
    def __init__(self, args):
        self.seed = args.lite.resolve(strict=True)
        self.native = args.native.resolve(strict=True)
        self.env = dict(os.environ, LITE_NATIVE=str(self.native))
        args.out.mkdir(parents=True, exist_ok=True)
        self.root = Path(tempfile.mkdtemp(dir=args.out.resolve(), prefix="driver-"))
        self.work = self.root / "项目 with spaces"
        shutil.copytree(ROOT / "tests/v06/driver", self.work)
        for name in ("add", "cycle"):
            shutil.copyfile(ROOT / f"examples/{name}.lite", self.work / f"{name}.lite")
        self.project = ["--project", "lite.toml", "--target", "demo", "--profile", "dev"]
        self.lock = self.work / "lite.toolchain.lock"
        self.cases = []

    def call(self, name, argv, code=0, *, env=None, action=None, stdin=b""):
        path = self.root / name
        path.mkdir()
        save(path / "request.json", dict(argv=list(map(str, argv)), expected_exit=code))
        (path / "stdin").write_bytes(stdin)
        with (path / "stdout").open("wb") as out, (path / "stderr").open("wb") as err:
            with subprocess.Popen(argv, cwd=self.work, env=self.env | (env or {}), stdin=subprocess.PIPE,
                                  stdout=out, stderr=err) as proc:
                try:
                    if action:
                        action(proc)
                    proc.communicate(stdin, timeout=180)
                finally:
                    if proc.poll() is None:
                        proc.kill()
                        proc.wait()
        save(path / "exit.json", proc.returncode)
        require(proc.returncode == code, f"{name} expected exit {code}, got {proc.returncode}")
        self.cases.append(name)
        return (path / "stdout").read_bytes()

    def build(self, name, args, code=0, **kwargs):
        data = json.loads(self.call(name, [self.native, "build", *args, "--json", "--json-version", "2"],
                                    code, **kwargs))
        require(data["version"] == 2 and data["backend"] == "selfhost", name)
        require(data["ok"] == (code == 0) and data["cache"] == "disabled", name)
        if code:
            require(data["diagnostics"] and not data["artifacts"] and not data["output"], name)
            require(data["publication"] in ("not_published", "superseded"), name)
        elif "--plan" not in args:
            require(data["publication"] == "published" and data["cleanup"] == "kept", name)
            pointer = json.loads(Path(data["manifest"]).read_bytes())
            for key in ("generation", "artifacts", "output", "snapshot", "sha256"):
                require(data[key] == pointer[key], f"{name} manifest {key}")
            for key, file in data["artifacts"].items():
                path = Path(file)
                require(path.parent.name == data["generation"] and path.is_relative_to(self.work), name)
                require(digest(path) == data["sha256"][key], f"{name} SHA-256 {key}")
            require(data["output"] in data["artifacts"].values(), name)
            require(all(p["exit"] == 0 for p in data["phases"]), name)
            actual = [{"stage": p["stage"], "argv": p["argv"]} for p in data["phases"]]
            require(actual == data["toolchain"]["planned"], f"{name} execution differs from plan")
        return data

    def prepare(self):
        missing = self.build("missing-lock", [*self.project, "--locked"], 2)
        require(not missing["phases"] and "lite.toolchain.lock" in missing["message"], "missing lock")
        unknown = self.build("no-tools", [*self.project, "--plan"], env={"LITE_LLC": ""})
        require(unknown["status"] == "unknown" and not unknown["phases"], "plan must not run tools")
        self.call("lock", [self.seed, "toolchain", "lock", "--project", "lite.toml", "--json"])
        plan = self.build("plan", [*self.project, "--plan", "--locked", "--why"])
        require(plan["status"] == "planned" and not plan["phases"], "unexpected plan")
        require("-passes=verify,default<Oz>,verify" in plan["toolchain"]["planned"][0]["argv"], "Oz")
        require(plan["config"]["no_gc"] and plan["config"]["optimize"] == "size", "profile")
        raw = self.lock.read_bytes()
        (self.root / "original.lock").write_bytes(raw)
        for key in ("abi", "native", "std", "llc", "rt", "lib.kernel32.lib", "dep.link.msvcp140.dll"):
            prefix = key.encode() + b"="
            line = next(line for line in raw.splitlines() if line.startswith(prefix))
            changed = line[:-1] + (b"1" if line[-1:] == b"0" else b"0")
            bad = raw.replace(line + b"\n", changed + b"\n")
            self.lock.write_bytes(bad)
            name = "bad-" + key
            rejected = self.build(name, [*self.project, "--locked"], 2)
            (self.root / name / "bad.lock").write_bytes(bad)
            require(not rejected["phases"] and key in rejected["message"], name)
        self.lock.write_bytes(raw)
        for name, args in (("duplicate", ["--no-gc", "--no-gc"]), ("conflict", ["--all-targets"]),
                           ("bad-jobs", ["--jobs", "2147483648"]), ("unknown", ["--optimize", "fast"])):
            self.build(name, [*self.project, *args], 2)
        require(not (self.work / ".lite").exists(), "read-only request wrote outputs")

    def stages(self):
        verified = json.loads(self.call("verify", [self.native, "verify", "--mir", "--json"]))
        require(verified["ok"] and verified["status"] == "passed", "MIR self-test")
        query = self.call("why", [self.native, "mir", "add.lite", "--why", "--offset", "60",
                                  "--max-bytes", "4096", "--json"])
        require(len(query) <= 4096 and json.loads(query)["result"], "MIR query")
        for emit, key, tools in (("mir", "mir", []), ("llvm-ir", "ir", ["opt"]),
                                 ("obj", "object", ["opt", "llc"])):
            env = {"LITE_LINK": ""}
            if emit != "obj":
                env["LITE_LLC"] = ""
            if emit == "mir":
                env["LITE_OPT"] = ""
            data = self.build(emit, ["add.lite", "--locked", "--emit", emit], env=env)
            require(list(data["artifacts"]) == [key] and [p["stage"] for p in data["phases"]] == tools, emit)
            content = Path(data["output"]).read_bytes()
            if emit == "mir":
                require(json.loads(content)["bodies"], "empty MIR")
            elif emit == "llvm-ir":
                require(b"@main(" in content and b"x86_64-pc-windows-msvc" in content, emit)
            else:
                require(content[:2] == b"\x64\x86" and len(content) > 60, emit)
        for linker in ("msvc", "lld"):
            args = ["add.lite", "--debug", "lines", "--profile", "release", "--reproducible",
                    "--no-cache", "--linker", linker]
            if linker == "msvc":
                args.append("--locked")
            data = self.build(linker, args)
            require("pdb" in data["artifacts"] and "gc" not in data["toolchain"]["files"], linker)
            require([p["stage"] for p in data["phases"]] == ["opt", "llc", "link"], linker)
            require("-passes=verify,default<O2>,verify" in data["phases"][0]["argv"], linker)
            self.call(linker + "-run", [data["output"]], 42)
        wide = self.build("wide", ["args.lite", "--locked", "--no-gc"])
        self.call("wide-run", [wide["output"], "中文", "two words"], 2)
        probe = self.build("gc-probe", ["cycle.lite", "--test-runtime", "--locked"])
        require({"gc_test", "rt_test"} <= probe["toolchain"]["files"].keys(), "wrong GC runtime")
        self.call("cycle-run", [probe["output"]])
        require(b"live=0" in (self.root / "cycle-run/stderr").read_bytes(), "probe did not run")
        rejected = self.build("gc-forbid", ["cycle.lite", "--no-gc"], 1)
        require("E0501" in {d["code"] for d in rejected["diagnostics"]}, "missing E0501")

    def publication(self):
        args = [*self.project, "--locked"]
        data = self.build("first", args)
        require("-passes=verify,default<Oz>,verify" in data["phases"][0]["argv"], "dev manifest")
        self.call("first-run", [data["output"]], 42)
        manifest = Path(data["manifest"])
        baseline = manifest.read_bytes()
        folder = manifest.parent
        previous = set(folder.iterdir())
        source = self.work / "src/cmd/demo/main.lite"
        original = source.read_bytes()
        updated = original.replace(b"38, 4", b"38, 5")
        require(updated != original, "invalid mutation")
        source.write_bytes(original + b"\nint Unused() { return Absent(); }\n")
        (self.root / "bad-input.lite").write_bytes(source.read_bytes())
        bad = self.build("unused-error", args, 1)
        require(any(d["code"] == "E0103" for d in bad["diagnostics"]) and not bad["phases"], "unused error")
        require(manifest.read_bytes() == baseline, "rejected source replaced executable")
        source.write_bytes(original)

        # Inject faults only in this test's own newly allocated project.
        def inject(proc, effect):
            while proc.poll() is None:
                for directory in set(folder.iterdir()) - previous:
                    if directory.is_dir() and (directory / "program.ll").exists():
                        effect(directory)
                        return
                time.sleep(0.002)
            raise AssertionError("missed fault injection window")

        def collide(directory):
            (directory / "instances.json").mkdir()

        def edit(_):
            old = source.stat()
            source.write_bytes(updated)
            os.utime(source, ns=(old.st_atime_ns, old.st_mtime_ns))

        def replace(_):
            temp = folder / "same-content.json"
            temp.write_bytes(baseline)
            temp.replace(manifest)

        for name, effect, stage in (("manifest-failure", collide, "instances"),
                                    ("same-time-edit", edit, "recheck"), ("new-generation", replace, "lock")):
            failure = self.build(name, args, 2, action=lambda proc: inject(proc, effect))
            require(failure["stage"] == stage and failure["cleanup"] == "closed", name)
            require(failure["phases"][-1]["stage"] == "link", name)
            require(manifest.read_bytes() == baseline and set(folder.iterdir()) == previous, name)
            if name == "new-generation":
                require(failure["publication"] == "superseded", name)
        changed = self.build("next", args)
        require(changed["generation"] != data["generation"], "generation did not advance")
        self.call("next-run", [changed["output"]], 43)
        self.call("original-run", [data["output"]], 42)

    def run(self):
        self.prepare()
        self.stages()
        self.publication()


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--native", type=Path, required=True)
    parser.add_argument("--lite", type=Path, required=True)
    parser.add_argument("--out", type=Path, default=ROOT / "target/v06/driver")
    args = parser.parse_args()
    suite = Suite(args)
    print(suite.root, flush=True)
    result = {"status": "incomplete", "native": digest(suite.native), "cases": suite.cases}
    try:
        suite.run()
        result["status"] = "passed"
    finally:
        save(suite.root / "report.json", result)
    print(f"passed {len(suite.cases)} invocations")


if __name__ == "__main__":
    main()
