"""A32 independent lexer rebuild. Only a passed lexer stage can return zero."""

import argparse
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

sys.dont_write_bytecode = True
sys.path.insert(0, str(Path(__file__).resolve().parent))
from v06_bootstrap import corpus, evidence, isolation
from v06_bootstrap.isolation import LOCK, STD, require, save, hashfile, prepare, clean_env

ROOT = corpus.ROOT
PROFILES = {"dev": ["--profile", "dev"], "release": ["--profile", "release"],
            "size": ["--profile", "release", "--optimize", "size"]}
COMMON = ["--locked", "--no-gc", "--no-cache", "--reproducible", "--debug", "none",
          "--json", "--json-version", "2"]


class Unsupported(Exception):
    pass


class Divergence(Exception):
    pass


def executable(name):
    value = os.environ.get("LITE_VERIFY_" + name, "")
    if not value or not Path(value).is_absolute():
        raise OSError(f"set LITE_VERIFY_{name} to an absolute executable path")
    path = Path(value).resolve(strict=True)
    if not path.is_file():
        raise OSError(f"not a file: {path}")
    return path


def reference_path(seed):
    if "LITE_VERIFY_REFERENCE" in os.environ:
        return executable("REFERENCE")
    for parent in (seed.parent, ROOT / "target/release"):
        path = parent / "lexer-reference.exe"
        if path.is_file():
            return path.resolve()
    raise OSError("build lexer-reference.exe or set LITE_VERIFY_REFERENCE")


class Verification:
    def __init__(self, out, result):
        self.out, self.result = out, result
        self.builds = {}
        self.seed = out / "prepare/lite.exe"
        self.native = out / "isolated/native.exe"

    def build(self, label, files, profile, target=None, *, rejected=False, mir=False, reuse=None):
        from v06_bootstrap import wintrace
        self.result["step"] = label
        stage = self.out / label
        stage.mkdir()
        work = reuse or stage / "project"
        if reuse is None:
            prepare(work, files)
        before = evidence.inventory(work)
        if not reuse:
            require(not before, "expected empty output")
        seed = label.startswith("prepare/")
        driver = self.seed if seed else self.native
        backend = "seed" if seed else "selfhost"
        require(hashfile(driver) == self.lock["seed" if seed else "native"], "driver mismatch")
        if target:
            request = ["--project", "lite.toml", "--target", target]
            required = [Path("lite.toml"), Path("src/cmd") / target / "main.lite"]
            if target == "lexer":
                required.append(corpus.SCANNER)
        else:
            source = next(iter(files))
            request = [str(source)]
            required = [Path(k) for k in files if str(k).endswith(".lite")]
        if not rejected:
            required.append(Path(LOCK))
        argv = [driver, "build", *request, *PROFILES[profile], *COMMON]
        if mir:
            argv.extend(["--emit", "mir"])
        temp = work / "temp"
        temp.mkdir(exist_ok=bool(reuse))
        env = self.tools.environment(temp)
        at = files[corpus.SCANNER].index(b"unknownLetter") if rejected and target else None
        save(stage / "request.json", dict(argv=argv, cwd=work, env=env,
             files={str(p): corpus.digest(v) for p, v in files.items()},
             expected_exit=int(rejected), required_reads=required,
             expected_error=dict(code="E0103", start=at, end=at + len("unknownLetter"))
             if at is not None else None))
        gate = isolation.Boundary(driver, work, self.tools, before)
        trace = stage / "trace"
        code, events = wintrace.run(argv, work, env, trace, gate.allowed, policy=gate, timeout=600)
        out, err = (trace / "stdout").read_bytes(), (trace / "stderr").read_bytes()
        require(all((work / k).read_bytes() == v for k, v in files.items()), "compiler changed input")
        if code == 2:
            if out and evidence.decode(out).get("status") == "unsupported":
                raise Unsupported(f"unsupported in {label}")
            raise OSError(f"compiler or tool failure in {label}, see trace/stdout and trace/stderr")
        require(code == int(rejected), f"{label}: expected exit {int(rejected)}, got {code}")
        report = evidence.decode(out)
        require(report["version"] == 2 and report["backend"] == backend, "wrong build identity")
        isolation.audit(events, driver, self.tools, [work / p for p in required], profile, rejected, mir)
        if rejected:
            evidence.rejected_build(work, before, report, at)
            exe, details = None, dict(diagnostics=report["diagnostics"])
        else:
            require(not err, f"unexpected build stderr in {label}")
            exe, details = evidence.publication(work, report, target == "lexer", mir)
            if target == "lexer" and not mir and "mir" in self.builds and label in PROFILES:
                require(details["mir"] == self.builds["mir"]["mir"],
                        "published lexer instances or counts differ from the full MIR")
        details.update(exit=code, process_count=sum(e["kind"] == "start" for e in events),
                       opened=sum(e["kind"] == "open" for e in events))
        save(stage / "verified.json", details)
        self.builds[label] = details
        return code, out, err, exe

    def inputs(self, project):
        self.result["step"] = "identity"
        seed, native = executable("SEED"), executable("NATIVE")
        reference = reference_path(seed)
        files = isolation.project_inputs(project)
        lock = self.lock = isolation.lock_fields(files[Path(LOCK)])
        require(hashfile(seed) == lock["seed"] and hashfile(native) == lock["native"],
                "supplied seed/native do not match the lock")
        require(len({lock["native"], lock["seed"], hashfile(reference)}) == 3,
                "reference, native and seed must be independent")
        std = project.parent.parent / "std"
        if not std.is_dir():
            std = ROOT / "std"
        std_files = {Path(p.name): p.read_bytes() for p in std.glob("*.lite")}
        content = b"".join(std_files[Path(name + ".lite")] for name in STD)
        require(corpus.digest(content) == lock["std"], "locked std mismatch")
        prepare(self.out / "std", std_files)
        self.seed.parent.mkdir()
        shutil.copyfile(seed, self.seed)
        self.reference = self.out / "reference/lexer-reference.exe"
        self.reference.parent.mkdir()
        shutil.copyfile(reference, self.reference)
        save(self.out / "identity.json", dict(seed=seed, native=native, project=project,
             reference=reference, reference_sha256=hashfile(self.reference), lock=lock,
             sources={str(k): corpus.digest(v) for k, v in files.items()}))
        self.tools = isolation.Tools(self.out / "tools", lock, seed)
        return files

    def run(self, project):
        files = self.inputs(project)
        lock_file = {Path(LOCK): files[Path(LOCK)]}
        _, _, _, add = self.build("prepare/add", {Path("add.lite"): (ROOT / "examples/add.lite").read_bytes(),
                                                  **lock_file}, "release")
        trial = subprocess.run([add], cwd=add.parent, env=clean_env(add.parent),
                               capture_output=True, timeout=15)
        save(self.out / "prepare/add/run.json", dict(exit=trial.returncode, stdout=trial.stdout.hex(),
             stderr=trial.stderr.hex(), expected_exit=42))
        require((trial.returncode, trial.stdout, trial.stderr) == (42, b"", b""), "add smoke failed")
        _, _, _, fresh = self.build("prepare/native", files, "release", "native")
        require(hashfile(fresh) == self.lock["native"], "fresh native differs from locked candidate")
        self.native.parent.mkdir()
        shutil.copyfile(fresh, self.native)
        self.tools.recheck()
        self.build("mir", files, "release", "lexer", mir=True)
        self.result["corpus"] = {}
        for profile in ("release", "dev", "size"):
            _, _, _, lexer = self.build(profile, files, profile, "lexer")
            folder = self.out / profile
            if profile == "release":
                self.variants(lexer, folder, "original")
            self.result["step"] = profile + "/corpus"

            def probe(name, inputs, rejected):
                return self.build(profile + "/" + name, {**inputs, **lock_file}, profile,
                                  rejected=rejected)

            counts = corpus.run_suite(lexer, self.reference, folder / "project", self.out / "std",
                                      folder, clean_env(folder), probe, io_checks=profile != "size")
            self.result["corpus"][profile] = {k: counts[k] for k in ("historical", "current", "extra", "distinct")}
            if counts["failures"]:
                raise Divergence(f"{profile}: {counts['failures'][0]}")
        scanner = files[corpus.SCANNER]
        for change in ("arrow", "restore", "held", "invalid"):
            edited = scanner if change == "restore" else corpus.mutate(scanner, change)
            variant = {**files, corpus.SCANNER: edited}
            _, _, _, exe = self.build(change, variant, "release", "lexer", rejected=change == "invalid")
            if exe:
                self.variants(exe, self.out / change, change)
        # Also verify a failed rebuild against an already published generation.
        _, _, _, previous = self.build("published", files, "release", "lexer")
        work = self.out / "published/project"
        (work / corpus.SCANNER).write_bytes(variant[corpus.SCANNER])
        self.build("rejected", variant, "release", "lexer", rejected=True, reuse=work)
        self.variants(previous, self.out / "rejected", "original")
        self.tools.recheck()
        self.result.update(step="done", verified_targets=["lexer"], variant_runs=50)

    def variants(self, exe, folder, change):
        failures = corpus.run_variants(exe, folder, clean_env(folder), change)
        if failures:
            raise Divergence(f"{folder.name}: {failures}")


def main():
    cli = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    cli.add_argument("--bootstrap", action="store_true", required=True)
    cli.add_argument("--stage", choices=["lexer"], required=True)
    cli.add_argument("--project", type=Path, required=True)
    cli.add_argument("--locked", action="store_true", required=True)
    cli.add_argument("--json", action="store_true")
    cli.add_argument("--json-version", choices=["2"])
    args = cli.parse_args()
    code = 2
    result = dict(version=2, command="verify", stage="lexer", full_bootstrap=False,
                  verified_targets=[], status="failed", ok=False, complete=False)
    out = None
    try:
        project = args.project.resolve(strict=True)
        parent = Path(os.environ.get("LITE_VERIFY_ROOT", ROOT / "target/v06/isolation")).resolve()
        require(not parent.is_relative_to(project.parent), "evidence root inside project")
        parent.mkdir(parents=True, exist_ok=True)
        out = Path(tempfile.mkdtemp(prefix="a32-", dir=parent))
        result["evidence"] = str(out)
        run = Verification(out, result)
        try:
            run.run(project)
        finally:
            save(out / "builds.json", run.builds)
        result.update(ok=True, status="passed", complete=True)
        code = 0
    except (subprocess.TimeoutExpired, TimeoutError) as exc:
        result.update(status="timeout", error=str(exc))
    except Unsupported as exc:
        result.update(status="unsupported", error=str(exc))
    except Divergence as exc:
        result.update(status="diverged", error=str(exc))
        code = 1
    except isolation.Violation as exc:
        result.update(error=str(exc))
        code = 1
    except Exception as exc:
        result.update(error=f"{type(exc).__name__}: {exc}")
    if out:
        save(out / "summary.json", result)
    if args.json:
        sys.stdout.buffer.write(json.dumps(result, separators=(",", ":")).encode() + b"\n")
    else:
        print("A32 lexer", result["status"], result.get("error", ""), result.get("evidence", ""))
    return code


if __name__ == "__main__":
    sys.exit(main())
