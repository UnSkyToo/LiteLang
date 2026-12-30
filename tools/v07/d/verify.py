"""Local Windows build-driver checks. Test side only. Keep every invocation."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import time

ROOT = Path(__file__).resolve().parents[3]


def digest(path):
    return hashlib.sha256(Path(path).read_bytes()).hexdigest()


def save(file, value):
    file.write_text(json.dumps(value, ensure_ascii=False, indent=2) + "\n", encoding="utf8")


class Trial:
    def __init__(self, compiler, toolchain, run, lib):
        self.compiler = compiler.resolve(strict=True)
        self.root = ROOT / "target" / "v07" / "D" / "verify" / run
        self.root.mkdir(parents=True)
        self.env = {k: os.environ[k] for k in ("SystemRoot", "TEMP", "TMP")}
        self.env.update(PATH=str(Path(os.environ["SystemRoot"]) / "System32"),
                        LITE_TOOLCHAIN=str(toolchain.resolve(strict=True)), LIB=lib)
        msvc = Path(lib.split(";")[0]).parents[1] / "bin/Hostx64/x64/link.exe"
        self.env["LITE_LINK"] = str(msvc.resolve(strict=True))
        save(self.root / "inputs.json", {
            "compiler": str(self.compiler), "sha256": digest(self.compiler),
            "native": digest(self.compiler.with_name("native.exe")),
            "scheduler": digest(toolchain / "bin" / "lite-jobs.exe"),
            "toolchain": str(toolchain.resolve()), "lib": lib, "msvc": digest(msvc),
        })

    def call(self, name, cwd, command, status=0, env=None, structured=True):
        record = self.root / name
        record.mkdir()
        cmd = list(map(str, command))
        save(record / "request.json", dict(cwd=str(cwd), argv=cmd, expected=status, override=env))
        start = time.perf_counter_ns()
        p = subprocess.run(cmd, cwd=cwd, env=self.env | (env or {}), capture_output=True, timeout=1800)
        elapsed = (time.perf_counter_ns() - start) // 1000
        (record / "stdout").write_bytes(p.stdout)
        (record / "stderr").write_bytes(p.stderr)
        save(record / "result.json", dict(exit=p.returncode, elapsed_us=elapsed))
        print(name, p.returncode, elapsed, flush=True)
        assert p.returncode == status, (name, p.stderr[:512], p.stdout[:1024])
        if structured:
            assert p.stdout.endswith(b"\n") and not p.stderr, name
            result = json.loads(p.stdout)
            assert result["ok"] == (status == 0), name
            return result
        assert p.stdout == p.stderr == b"", name

    def build(self, name, cwd, args, status=0, env=None):
        row = self.call(name, cwd, [self.compiler, "build", *args, "--json"], status, env)
        if status:
            assert row.get("publication", "not_published") != "published"
            assert not row.get("output")
        elif "--plan" not in args:
            if row["version"] == 2:
                assert row["publication"] == "published"
                for entry in row["outputs"]:
                    assert entry["publication"] == "published"
                    assert entry["generation"] == row["generation"]
                    for key, path in entry["artifacts"].items():
                        assert digest(path) == entry["sha256"][key]
        return row

    def execute(self, name, cwd, row, status):
        self.call(name, cwd, [cwd / row["output"]], status, structured=False)

    def single(self):
        root = self.root / "单文件 space"
        root.mkdir()
        source = root / "main.lite"
        flags = ["main.lite", "--linker", "lld", "--no-cache", "--no-gc", "--reproducible"]
        for name, code in [("initial", 42), ("edit", 43), ("restore", 42)]:
            source.write_text(f"int Main() {{ return {code}; }}\n", encoding="utf8")
            row = self.build(name, root, flags)
            assert [p["stage"] for p in row["commands"]] == ["opt", "llc", "link"]
            assert all(p["exit"] == 0 for p in row["commands"])
            self.execute(name + "-run", root, row, code)
        previous = digest(row["manifest"])
        source.write_text("int Main() { return unknown; }\n", encoding="utf8")
        error = self.build("bad-source", root, flags, 1)
        assert error["diagnostics"] and error["stage"] == "source"
        assert not error["generation"] and not error["phases"] and not error["executor"]
        assert len(error["outputs"]) == 1 and not error["outputs"][0]["output"]
        assert digest(row["manifest"]) == previous
        shutil.copyfile(ROOT / "examples/batch.lite", source)
        self.build("bad-link", root, flags, 2, {"LITE_LLD": str(root / "missing.exe")})
        assert digest(row["manifest"]) == previous
        # A valid AMD64 archive with no CRT symbols passes format checks,
        # then causes a real nonzero linker exit in this unlocked fixture.
        libs = self.env["LIB"]
        wrong = root / "missing CRT symbols"
        wrong.mkdir()
        kernel = next(p for d in libs.split(";") if (p := Path(d) / "kernel32.lib").is_file())
        shutil.copyfile(kernel, wrong / "libcmt.lib")
        failed = self.build("link-exit", root, flags, 2, {"LIB": str(wrong) + ";" + libs})
        assert failed["stage"] == "link" and failed["commands"][-1]["exit"] != 0
        assert digest(row["manifest"]) == previous and failed["cleanup"] == "closed"
        for name, options in [
            ("batch", ["--profile", "dev"]),
            ("speed", ["--profile", "release", "--optimize", "speed"]),
            ("size-lines", ["--profile", "release", "--optimize", "size", "--debug", "lines"]),
            ("probe", ["--test-runtime"]),
        ]:
            row = self.build(name, root, flags + options)
            if "--debug" in options:
                assert "pdb" in row["artifacts"]
            if name != "probe":
                self.execute(name + "-run", root, row, 42)
        for name, code in [("batch-strict", 22), ("batch-back", 42)]:
            text = (ROOT / "examples/batch.lite").read_bytes()
            source.write_bytes(text.replace(b"x >= limit", b"x > limit") if code == 22 else text)
            self.execute(name + "-run", root, self.build(name, root, flags), code)
        for emit in ("mir", "llvm-ir", "obj"):
            row = self.build(emit, root, flags + ["--emit", emit])
            assert list(row["artifacts"]) == [{"llvm-ir": "ir", "obj": "object"}.get(emit, emit)]
        assert not (root / ".lite/build/cache.json").exists()
        source.write_text("int Main() { return 42; }\n", encoding="utf8")
        for version in [1, 2]:
            args = ["main.lite"] + ([] if version == 1 else ["--json-version", "2"])
            row = self.build(f"legacy-{version}", root, args)
            assert row["version"] == version and row["output"] == "main.exe"
            assert ("result" in row) == (version == 2)
            for name in ("program.ll", "program.obj", "program.map"):
                assert (root / ".lite/main" / name).stat().st_size > 0
            if version == 2:
                assert row["targets"] == ["main.lite"] and row["coverage"]["complete"]
                assert row["page"]["total"] == 3 and row["result"]["output"] == "main.exe"
                assert row["inputs"][0]["fingerprint"] == "sha256:" + digest(source)
            facts = row if version == 1 else row["result"]
            assert facts["instances"][0]["declaration"] == "Main"
            assert facts["requires_gc"] is False and facts["io"] == []
            self.execute(f"legacy-{version}-run", root, row, 42)
        shutil.copyfile(ROOT / "examples/batch.lite", source)
        old = self.build("legacy-generic", root, ["main.lite"])
        call = next(item for item in old["instances"] if item["declaration"] == "Batch.ReportTo")
        assert call["owner_type_arguments"] == ["int"] and call["function_type_arguments"] == ["Total"]
        assert (call["site"]["start"], call["site"]["end"]) == (596, 648)
        shutil.copyfile(ROOT / "examples/cycle.lite", source)
        self.build("cycle-forbidden", root, flags, 1)
        row = self.build("cycle", root, ["main.lite", "--linker", "lld", "--no-cache"])
        assert row["config"]["gc"] and "gc" in row["toolchain"]["files"]

    def project(self, name, reverse):
        root = self.root / name
        root.mkdir()
        (root / "lite.toml").write_bytes(
            b'[project]\nname="example"\nsource="src"\n[targets]\nbeta="b"\nalpha="a"\n')
        for module, code in ([("a", 41), ("b", 42)][::-1] if reverse else [("a", 41), ("b", 42)]):
            folder = root / "src" / module
            folder.mkdir(parents=True)
            (folder / "entry.lite").write_bytes(f"int Main() {{ return {code}; }}\n".encode())
        return root

    def many(self):
        root = self.project("targets", False)
        base = ["--project", "lite.toml", "--all-targets", "--profile", "dev", "--linker", "lld",
                "--reproducible", "--json-version", "2"]
        for i, args in enumerate([["--jobs", "0"], ["--jobs", "2147483648"], ["--jobs", "1", "--jobs", "2"],
                                  ["--target", "alpha"], ["--cursor", "bad"], ["--max-bytes", "300"]]):
            self.build(f"invalid-{i}", root, base + args, 2)
        offline = {"LITE_OPT": str(root / "absent.exe")}
        plan = base + ["--plan", "--why"]
        row = self.build("plan", root, plan, env=offline)
        assert row["tools"]["base"]["status"] == "unknown"
        assert row["outputs"][0]["phases"][2]["reason"] == "awaiting_object"
        assert row["outputs"][0]["inputs"]["src/a/entry.lite"] == dict(
            id="sha256:" + digest(root / "src/a/entry.lite"), module="a", index=0, embedded=False)
        first = self.build("page", root, plan + ["--max-bytes", "1024"], env=offline)
        assert (self.root / "page/stdout").stat().st_size <= 1024
        next_args = plan + ["--max-bytes", "1024", "--cursor", first["cursor"]]
        second = self.build("next", root, next_args, env=offline)
        assert second["start"] == len(first["items"])
        tiny = self.build("tiny", root, plan + ["--max-bytes", "1"], 2, offline)
        self.build("fit", root, plan + ["--max-bytes", str(tiny["required_bytes"])], env=offline)
        assert (self.root / "fit/stdout").stat().st_size == tiny["required_bytes"]
        extra = root / "src/b/extra.lite"
        extra.write_bytes(b"// changed\n")
        self.build("stale", root, next_args, 2, offline)
        extra.unlink()
        self.build("missing-lock", root, plan + ["--locked"], 2)
        assert not (root / ".lite").exists()
        self.call("lock", root, [self.compiler, "toolchain", "lock", "--project", "lite.toml",
                                 "--linker", "lld", "--json"])
        lock = root / "lite.toolchain.lock"
        pristine = lock.read_bytes()
        assert b"jobs=" in pristine
        args = base + ["--locked", "--timings"]
        parallel = args + ["--jobs", "2"]
        lock.write_bytes(pristine.replace(b"jobs=", b"jobs=0"))
        failure = self.build("bad-jobs-lock", root, parallel, 2)
        assert not failure.get("executor") and not failure["outputs"]
        lock.write_bytes(b"".join(line for line in pristine.splitlines(True) if not line.startswith(b"jobs=")))
        self.build("missing-helper-lock", root, parallel + ["--plan"], 2)
        lock.write_bytes(pristine)
        cold = self.build("cold", root, args + ["--jobs", "1"])
        assert cold["timings"]["workers"] == 1
        assert [r["target"] for r in cold["outputs"]] == ["alpha", "beta"]
        assert all(len(r["commands"]) == 3 for r in cold["outputs"])
        hot = self.build("hot", root, parallel)
        tasks = hot["timings"]["tasks"]
        assert len({t["pid"] for t in tasks}) == 2
        assert max(t["start_us"] for t in tasks) < min(t["end_us"] for t in tasks)
        assert all(t["reaped"] for t in tasks)
        assert all(r["commands"] == [] and r["cache"] == "hit" for r in hot["outputs"])
        assert all(p["result"] == "hit" for r in hot["outputs"] for p in r["phases"])
        for i, code in enumerate([41, 42]):
            self.execute("hot-" + str(i), root, hot["outputs"][i], code)
        src = root / "src/b/entry.lite"
        before = src.stat()
        src.write_bytes(src.read_bytes().replace(b"42", b"43"))
        os.utime(src, ns=(before.st_atime_ns, before.st_mtime_ns))
        assert src.stat().st_mtime_ns == before.st_mtime_ns and src.stat().st_size == before.st_size
        changed = self.build("local-edit", root, parallel)
        assert [r["cache"] for r in changed["outputs"]] == ["hit", "miss"]
        self.execute("changed-run", root, changed["outputs"][1], 43)
        obj = Path(changed["outputs"][0]["artifacts"]["object"])
        data = obj.read_bytes()
        obj.write_bytes(b"!" + data[1:])
        repaired = self.build("corrupt", root, parallel)
        assert repaired["outputs"][0]["phases"][1]["reason"] == "invalid_blob"
        self.execute("repair-run", root, repaired["outputs"][0], 41)
        catalog = root / ".lite/build/cache.json"
        catalog.write_bytes(b"{}")
        repaired = self.build("bad-index", root, parallel)
        assert all(r["phases"][1]["reason"] == "invalid_index" for r in repaired["outputs"])
        trimmed = self.build("capacity", root, parallel + ["--cache-bytes", "1"])
        assert trimmed["cache"]["entries"] == 0
        index_id = digest(catalog)
        pure = self.build("uncached", root, parallel + ["--no-cache"])
        assert digest(catalog) == index_id
        assert all(len(r["commands"]) == 3 for r in pure["outputs"])
        pointer = Path(pure["manifest"])
        original = pointer.read_bytes()
        src.write_bytes(b"int Main() { return missing; }\n")
        broken = self.build("partial-failure", root, parallel, 1)
        assert broken["cleanup"] == "none" and pointer.read_bytes() == original
        assert not broken["executor"] and not broken["generation"] and not broken["outputs"]
        assert lock.read_bytes() == pristine
        src.write_bytes(b"int Main() { return 43; }\n")
        pointer.write_bytes(b"{}")
        self.build("damaged-pointer", root, parallel, 2)
        assert pointer.read_bytes() == b"{}"
        pointer.write_bytes(original)
        other = self.project("顺序 reversed", True)
        shutil.copyfile(lock, other / lock.name)
        compare = self.build("fresh-order", other, parallel + ["--no-cache"])
        assert not (other / ".lite/build/cache.json").exists()
        for a, b in zip(cold["outputs"], compare["outputs"], strict=True):
            for key in ["ir", "object", "exe"]:
                assert a["sha256"][key] == b["sha256"][key], (key, a["target"])
        self.races(other, parallel + ["--no-cache"], compare)
        (other / ".lite/build/cache.json").mkdir()
        committed = self.build("blocked-index", other, parallel)
        assert committed["publication"] == "published" and committed["cache"]["reason"]
        self.execute("after-index-fault", other, committed["outputs"][0], 41)
        # A source rejection now precedes dispatch. Fail a worker's tool
        # lookup instead to exercise cancellation and reaping after dispatch.
        cancelled = self.build("cancel-pending", other, args + ["--jobs", "1"], 2, offline)
        assert cancelled["timings"]["cancelled"] == 1
        assert len(cancelled["outputs"]) == 1 and cancelled["timings"]["tasks"][0]["reaped"]

    def races(self, root, args, good):
        """Inject external changes after observation. Do not modify the compiler."""
        pointer = Path(good["manifest"])
        initial = pointer.read_bytes()
        for name in ("superseded", "blocked-switch", "blocked-sidecar", "changed-object", "blocked-cleanup"):
            record = self.root / name
            record.mkdir()
            before = set(pointer.parent.glob("v-*"))
            argv = [str(self.compiler), "build", *args, "--json"]
            save(record / "request.json", dict(cwd=str(root), argv=argv, expected=2))
            with subprocess.Popen(argv, cwd=root, env=self.env, stdout=subprocess.PIPE,
                                  stderr=subprocess.PIPE) as proc:
                held = None
                try:
                    deadline = time.monotonic() + 60
                    while True:
                        dirs = set(pointer.parent.glob("v-*")) - before
                        if len(dirs) == 1 and (next(iter(dirs)) / "t0/program.ll").is_file():
                            stage = next(iter(dirs))
                            break
                        if proc.poll() is not None or time.monotonic() > deadline:
                            raise AssertionError(f"{name}: no new staging directory")
                        time.sleep(.005)
                    if name == "superseded":
                        replacement = pointer.with_suffix(".other")
                        replacement.write_bytes(initial)
                        os.replace(replacement, pointer)
                    elif name == "blocked-switch":
                        held = pointer.open("rb")
                    elif name in ("blocked-sidecar", "blocked-cleanup"):
                        (stage / "t0/instances.json").mkdir()
                        if name == "blocked-cleanup":
                            held = (stage / "held.txt").open("xb")
                    else:
                        # Swap the staged object after its worker's receipt.
                        while not (stage / "task-0.json").exists():
                            if proc.poll() is not None or time.monotonic() > deadline:
                                raise AssertionError("no worker receipt")
                            time.sleep(.005)
                        shutil.copyfile(good["outputs"][1]["artifacts"]["object"], stage / "t0/program.obj")
                    out, err = proc.communicate(timeout=120)
                finally:
                    if held:
                        held.close()
                    if proc.poll() is None:
                        proc.kill()
                        proc.communicate()
            (record / "stdout").write_bytes(out)
            (record / "stderr").write_bytes(err)
            save(record / "result.json", dict(exit=proc.returncode, stage=str(stage)))
            print(name, proc.returncode, flush=True)
            row = json.loads(out)
            assert proc.returncode == 2 and not row["ok"] and not err, name
            assert pointer.read_bytes() == initial
            assert row["publication"] == ("superseded" if name == "superseded" else "not_published")
            if name == "blocked-cleanup":
                assert stage.exists() and "system=" in row["cleanup"]
            else:
                assert not stage.exists() and row["cleanup"] == "closed", name
        self.execute("previous-still-valid", root, good["outputs"][0], 41)


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("lite", type=Path)
    parser.add_argument("toolchain", type=Path)
    parser.add_argument("--lib", default=os.environ.get("LIB"), required=not os.environ.get("LIB"))
    parser.add_argument("--run", default=str(time.time_ns()))
    opt = parser.parse_args()
    if not opt.run.isalnum():
        parser.error("run id must be alphanumeric")
    trial = Trial(opt.lite, opt.toolchain, opt.run, opt.lib)
    print(trial.root, flush=True)
    trial.single()
    trial.many()
    print("passed")
