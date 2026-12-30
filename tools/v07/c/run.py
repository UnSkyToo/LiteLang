"""Local C0 integration and fault injection. Run in the x64 developer shell.

Use --base <unmodified 5593cf4 selfhost> while sibling modules are changing.
By default take the current six-target selfhost. --host copies a frozen
six-target selfhost verbatim. The old --base projection retains five targets.
This does not replace the C2/C3 release checks.
"""

import argparse
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import time
import tomllib

ROOT = Path(__file__).resolve().parents[3]
JSON = ["--json", "--json-version", "2"]
FLAGS = ["--profile", "dev", "--linker", "lld", "--no-cache", "--reproducible", *JSON]
OP = "src/backend/mir_emit_ops.lite"
CORE = "src/semantics/check/driver.lite"
BAD = b"\nint BoundaryProbe() { return false; }\n"


def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def require(ok, detail):
    if not ok:
        raise AssertionError(detail)


def prepare(host, base, frozen):
    src = (base or frozen or ROOT / "selfhost").resolve()
    shutil.copytree(src / "src", host / "src",
                    ignore=shutil.ignore_patterns("mir*.lite") if base else None)
    shutil.copyfile(src / "lite.toml", host / "lite.toml")
    if base:
        # Include the checker's constant facts used by condition lowering.
        # Keep the previous driver's behavior except for its four imports.
        src = ROOT / "selfhost/src"
        shutil.copytree(src / "backend", host / "src/backend")
        for pattern in ["core*.lite", "model.lite", "pool.lite", "driver.lite", "constants.lite",
                        "body.lite", "body_functions.lite", "body_operators.lite", "call.lite",
                        "body_statements.lite", "call_constants.lite",
                        "flow*.lite", "report_diag.lite"]:
            for f in (src / "semantics/check").glob(pattern):
                shutil.copyfile(f, host / "src/semantics/check" / f.name)
        for name in ["main", "publish", "execute", "cli"]:
            f = host / f"src/driver/{name}.lite"
            data = f.read_bytes()
            require(b"import semantics.check;" in data, f)
            f.write_bytes(data.replace(b"semantics.check;", b"backend;").replace(b"check.", b"backend."))
    return {f.relative_to(host).as_posix(): digest(f) for f in host.rglob("*") if f.is_file()}


class Trial:
    def __init__(self, args):
        self.out = ROOT / "target/v07/C/acceptance" / str(time.time_ns())
        self.out.mkdir(parents=True)
        print(self.out, flush=True)
        self.env = dict(os.environ, LITE_TOOLCHAIN=str(args.c0.resolve() / "toolchain"))
        self.c0 = args.c0.resolve() / "native.exe"
        self.ref = args.c0.resolve() / "lite.exe"
        self.host = self.out / "clean"
        self.record("source", {"base": str(args.base), "host": str(args.host or ROOT / "selfhost"),
                               "native": digest(self.c0), "reference": digest(self.ref),
                               "files": prepare(self.host, args.base, args.host)})
        self.targets = tomllib.loads((self.host / "lite.toml").read_text("utf-8"))["targets"]
        expected = ["lexer", "parser", "resolver", "checker", "native"]
        if not args.base:
            expected.append("lite")
        require(self.targets == {t: "cmd." + t for t in expected}, self.targets)
        self.only = args.only
        self.calls = 0

    def record(self, name, value):
        (self.out / (name + ".json")).write_text(json.dumps(value, indent=2) + "\n", encoding="utf-8")

    def run(self, label, exe, args, code=0, no_tools=False):
        env = self.env
        if no_tools:
            env = dict(env, LITE_TOOLCHAIN=str(self.out / "missing-toolchain"))
        argv = [str(exe), *args]
        self.calls += 1
        self.record(label, {"argv": argv, "expected": code, "toolchain": env["LITE_TOOLCHAIN"]})
        p = subprocess.run(argv, cwd=self.out, env=env, capture_output=True, timeout=300)
        for stream in ["stdout", "stderr"]:
            (self.out / f"{label}.{stream}").write_bytes(getattr(p, stream))
        (self.out / f"{label}.exit").write_text(str(p.returncode), encoding="ascii")
        require(p.returncode == code, (label, p.returncode, p.stdout[:650], p.stderr[:350]))
        return p

    def build(self, label, tool, inputs, code=0, gc=False, probe=False):
        args = ["build", *inputs, *FLAGS]
        if not gc:
            args.append("--no-gc")
        if probe:
            args.append("--test-runtime")
        p = self.run(label, tool, args, code)
        report = json.loads(p.stdout)
        require(report["ok"] == (code == 0), label)
        if code:
            require(not report["output"] and report["publication"] == "not_published", label)
            require(report["stage"] == "generate" and report["status"] == "source_error", label)
            return report
        require(report["stage"] == "complete" and report["cache"] == "disabled", label)
        for key in ["exe", "ir", "object", "instances"]:
            artifact = Path(report["artifacts"][key]).resolve()
            require(artifact.is_relative_to(self.out) and digest(artifact) == report["sha256"][key], label)
        require(Path(report["output"]).resolve() == Path(report["artifacts"]["exe"]).resolve(), label)
        require(report["config"]["gc"] == gc and report["config"]["test_runtime"] == probe, label)
        return report

    def project(self, name, tool, host, target, code=0):
        return self.build(name, tool, ["--project", host + "/lite.toml", "--target", target], code)

    def copy_host(self, name):
        path = self.out / name
        shutil.copytree(self.host, path, ignore=shutil.ignore_patterns(".lite"))
        return path

    def isolation(self):
        # Build both unaffected tools from faulty sources, not an old binary.
        targets = self.targets
        consumers = ["native"] + (["lite"] if "lite" in targets else [])
        for name, broken in [("emitter", OP), ("semantic", CORE)]:
            host = self.copy_host(name)
            f = host / broken
            f.write_bytes(f.read_bytes() + BAD)
            mark = f.read_bytes().rindex(b"false")
            for target in ["resolver", "checker", *consumers]:
                failed = target in consumers or (target == "checker" and broken == CORE)
                r = self.project(f"{name}-{target}", self.tool, name, target, int(failed))
                if failed:
                    self.fault(r, broken, mark)
                if name == "emitter" and target == "checker":
                    self.checker = Path(r["output"])
            for target in ["resolver", "checker", *consumers, "all"]:
                failed = target in consumers or target == "all" or (target == "checker" and broken == CORE)
                select = ["--all-targets"] if target == "all" else ["--target", target]
                inputs = ["--project", name + "/lite.toml", *select, "--no-gc"]
                label = name + "-" + target
                p = self.run("ref-" + label, self.ref, ["check", *inputs, *JSON], int(failed), True)
                doc = json.loads(p.stdout)
                files = [entry["file"] for entry in doc["inputs"]]
                require((broken in files) == failed, label)
                if failed:
                    self.fault(doc, broken, mark)
                p = self.run("check-" + label, self.checker, [*inputs, "--count-only"], int(failed), True)
                summary = json.loads(p.stdout)
                require(summary["errors"] == int(failed) and summary["files"] == len(files), label)
                if "lite" in targets:
                    p = self.run("lite-" + label, self.lite, ["check", *inputs, *JSON], int(failed), True)
                    if failed:
                        self.fault(json.loads(p.stdout), broken, mark)
        # Inventory the unmodified project independently, including code
        # reachable only from the new CLI. Never assume a frozen file count.
        inventory = {}
        for target in [*targets, "all"]:
            select = ["--all-targets"] if target == "all" else ["--target", target]
            inputs = ["--project", "clean/lite.toml", *select, "--no-gc"]
            ref = self.run("inputs-" + target, self.ref, ["check", *inputs, *JSON], no_tools=True)
            files = [row["file"] for row in json.loads(ref.stdout)["inputs"]]
            rows = self.run("summary-" + target, self.checker, [*inputs, "--count-only"], no_tools=True)
            summary = json.loads(rows.stdout)
            require(summary["files"] == len(files) and not summary["truncated"] and not summary["blocked"], target)
            require((OP in files) == (target in consumers or target == "all"), target)
            inventory[target] = dict(files=files, counts=summary["counts"])
        require(set(inventory["all"]["files"]) == set().union(*(inventory[t]["files"] for t in targets)), "union")
        self.record("inventory", inventory)

    def counts(self):
        host = self.copy_host("counts")
        manifest = host / "lite.toml"
        manifest.write_bytes(manifest.read_bytes().replace(b"[targets]", b'[targets]\ncounts = "cmd.counts"', 1))
        entry = host / "src/cmd/counts"
        entry.mkdir()
        shutil.copyfile(Path(__file__).with_name("count_entry.lite"), entry / "main.lite")
        shutil.copyfile(Path(__file__).with_name("counts.lite"), host / "src/semantics/check/counts.lite")
        r = self.project("counts", self.tool, "counts", "counts")
        proof = self.run("counts-run", r["output"], [], no_tools=True)
        expected = b"ordinary rows 1 checks 2\ncallbacks rows 4 probes 2 checks 4\n"
        require(proof.stdout == expected and not proof.stderr, proof.stdout)
        if "lite" not in self.targets:
            return
        batch = "batch.lite"
        shutil.copyfile(ROOT / "examples" / batch, self.out / batch)
        questions = [dict(id="def", kind="definition", offset=603),
                     dict(id="call", kind="type", span=[596, 648], why=True),
                     dict(id="borrow", kind="ownership", offset=615)]
        single = {}
        for q, flags in zip(questions, [["--offset", "603"], ["--span", "596..648", "--why"],
                                        ["--offset", "615"]]):
            result = self.run("single-" + q["id"], self.lite,
                              [q["kind"], batch, *flags, *JSON, "--max-bytes", "65536"], no_tools=True)
            single[q["kind"]] = json.loads(result.stdout)["result"]
        repeat = [dict(q, id="repeat-" + q["id"]) for q in questions]
        for kind, group in [("one", questions[:1]), ("three", questions),
                            ("reverse", questions[::-1]), ("repeat", questions + repeat)]:
            label = "questions-" + kind
            self.record(label, dict(version=2, entry=batch, questions=group))
            p = self.run("batch-" + kind, self.lite, ["query", "--batch", label + ".json",
                         *JSON, "--max-bytes", "65536"], no_tools=True)
            data = json.loads(p.stdout)
            work = data["work"]
            require(all(work[k] == 1 for k in ("reads", "parses", "analyses")) and
                    work["body_checks"] == 4, work)
            require(not data["page"]["truncated"] and
                    [row["id"] for row in data["results"]] == [q["id"] for q in group], kind)
            for row in data["results"]:
                require(row["reliability"] == "known" and row["result"] == single[row["kind"]], row["id"])

    @staticmethod
    def fault(report, file, start):
        issues = report["diagnostics"]
        require(len(issues) == 1 and issues[0]["code"] == "E0104" and
                issues[0]["primary"] == {"file": file, "start": start, "end": start + 5}, issues)

    def gates(self):
        host = self.copy_host("gates")
        manifest = host / "lite.toml"
        manifest.write_bytes(manifest.read_bytes().replace(b"[targets]", b'[targets]\ngates = "cmd.gates"', 1))
        src = host / "src/cmd/gates/main.lite"
        src.parent.mkdir()
        program = Path(__file__).with_name("gates.lite").read_bytes()
        src.write_bytes(program)
        r = self.project("api", self.tool, "gates", "gates")
        self.run("api-run", r["output"], [], no_tools=True)
        for label, invalid in [
            ("world", "int Probe(check.World w) { return w.Owner; }"),
            ("target", "backend.CheckedTarget Probe() { return backend.CheckedTarget(); }"),
            ("verified", "backend.VerifiedMir Probe() { return backend.VerifiedMir(); }"),
            ("status", "backend.NativeResult Probe() { return backend.Emit(true); }"),
        ]:
            data = program + b"\n" + invalid.encode() + b"\n"
            (self.out / (label + ".input")).write_bytes(data)
            src.write_bytes(data)
            denied = self.project("deny-" + label, self.tool, "gates", "gates", 1)
            expected = "E0104" if label == "status" else "E0604"
            require(any(d["code"] == expected and d["primary"]["file"] == "src/cmd/gates/main.lite" and
                        d["primary"]["start"] > len(program) for d in denied["diagnostics"]), label)
        src.write_bytes(program)

    def examples(self):
        verify = self.run("verify", self.tool, ["verify", "--mir", *JSON], no_tools=True)
        require(json.loads(verify.stdout)["status"] == "passed", "invalid MIR suite")
        for index, code in enumerate([42, 43, 42]):
            name = f"answer{index}"
            program = f"int Main() {{ return {code}; }}\n".encode()
            (self.out / "answer.lite").write_bytes(program)
            (self.out / (name + ".input")).write_bytes(program)
            r = self.build(name, self.tool, ["answer.lite"])
            p = self.run(name + "-run", r["output"], [], code)
            require(not p.stdout and not p.stderr, name)
        cycle = "cycle.lite"
        shutil.copyfile(ROOT / "examples" / cycle, self.out / cycle)
        for probe in [False, True]:
            label = "cycle-probe" if probe else "cycle"
            r = self.build(label, self.tool, [cycle], gc=True, probe=probe)
            p = self.run(label + "-run", r["output"], [])
            # Windows CRT probes go to stderr in text mode (v06_oracle.check_probe).
            expected = b"lite:gc live=2\r\nlite:gc live=0\r\nlite:alloc calls=2 live=0\r\n" if probe else b""
            require(not p.stdout and p.stderr == expected, label)
        r = self.build("cycle-denied", self.tool, [cycle], 1)
        require([d["code"] for d in r["diagnostics"]] == ["E0501"], r)
        batch = (ROOT / "examples/batch.lite").read_bytes()
        for i, (body, expected) in enumerate([(batch, 42), (batch.replace(b"x >=", b"x >"), 22), (batch, 42)]):
            file = f"batch{i}.lite"
            (self.out / file).write_bytes(body)
            r = self.build("batch" + str(i), self.tool, [file])
            p = self.run("batch-run" + str(i), r["output"], [], expected)
            require(not p.stdout and not p.stderr, file)
        data = "// 中文\U0001f34e\r\nint Other() { return false; }\r\nint Main() { return 42; }\r\n".encode()
        (self.out / "bad.lite").write_bytes(data)
        self.fault(self.build("bad", self.tool, ["bad.lite"], 1), "bad.lite", data.index(b"false"))
        many = b"int Main() { return 42; }\n" + b"".join(
            f"int Error{i}() {{ return false; }}\n".encode() for i in range(505))
        (self.out / "truncated.lite").write_bytes(many)
        self.build("truncated", self.tool, ["truncated.lite"], 1)
        short = self.run("truncated-query", self.tool, ["mir", "truncated.lite", "--offset", "20",
                         "--why", "--max-bytes", "4096", "--no-gc", *JSON], 1, True)
        coverage = json.loads(short.stdout)["coverage"]
        require(coverage["truncated"] and coverage["mir"] == "blocked", coverage)
        for label, program, stdout in [
            ("condition", "int Main() { let n = 7; let ok = n * 6 == 42; if (ok && n > 0) { return 42; } }", b""),
            ("loop", "int Main() { let no = false; while (!no) { return 42; } }", b""),
            ("effects", 'bool Tick() { print("tick"); return false; }\n'
             'int Main() { if ((Tick() || true) == true) { return 42; } }', b"tick\n"),
        ]:
            file = label + ".lite"
            (self.out / file).write_bytes(program.encode())
            r = self.build(label, self.tool, [file])
            p = self.run(label + "-run", r["output"], [], 42)
            require(p.stdout == stdout and not p.stderr, label)
        for file, offset, status in [("batch0.lite", 596, 0), ("bad.lite", data.index(b"42"), 1)]:
            p = self.run("query-" + file, self.tool, ["mir", file, "--offset", str(offset), "--why",
                         "--max-bytes", "4096", "--no-gc", *JSON], status, True)
            page = json.loads(p.stdout)
            require(len(p.stdout) <= 4096 and p.stdout.endswith(b"\n"), file)
            require(page["coverage"]["complete"] == (status == 0), file)
            if status:
                require(page["coverage"]["mir"] == "blocked" and page["diagnostics"][0]["code"] == "E0104", file)

    def compare(self):
        program = b'int Main(List<string> args) {\n    if (args.Count < 1) { print("inside"); }\n    return 42;\n}\n'
        (self.out / "compare.lite").write_bytes(program)
        baseline = self.project("original-compiler", self.tool, "clean", "native")
        for name in ["original", "changed", "restored"]:
            tool = baseline["output"]
            if name != "original":
                host = self.copy_host(name)
                f = host / OP
                before = b'if (op == "<") { return "slt"; }'
                after = before.replace(b"slt", b"sle")
                require(f.read_bytes().count(before) == 1, "predicate")
                f.write_bytes(f.read_bytes().replace(before, after))
                if name == "restored":
                    f.write_bytes(f.read_bytes().replace(after, before))
                    require(digest(f) == digest(self.host / OP), name)
                r = self.project(name + "-compiler", self.tool, name, "native")
                tool = r["output"]
                for kind in ["ir", "object", "exe"]:
                    require((r["sha256"][kind] == baseline["sha256"][kind]) == (name == "restored"), kind)
            r = self.build(name, tool, ["compare.lite"])
            for n in range(3):
                p = self.run(f"{name}-{n}", r["output"], ["x"] * n, 42)
                expected = b"inside\n" if n == 0 or (n == 1 and name == "changed") else b""
                require(p.stdout == expected and not p.stderr, (name, n))

    def execute(self):
        self.clean = self.project("initial", self.c0, "clean", "native")
        self.tool = self.clean["output"]
        if "lite" in self.targets:
            self.lite = self.project("initial-lite", self.c0, "clean", "lite")["output"]
        if self.only != "isolation":
            self.counts()
        if self.only != "counts":
            self.isolation()
        if not self.only:
            self.examples()
            self.gates()
            self.compare()
        self.record("passed", {"invocations": self.calls, "targets": self.targets, "only": self.only})
        print(f"passed {self.calls} invocations")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--c0", type=Path, required=True, help="unpacked v0.6.0 development package")
    source = parser.add_mutually_exclusive_group()
    source.add_argument("--base", type=Path, help="v0.6.0 five-target selfhost with C/K overlay")
    source.add_argument("--host", type=Path, help="frozen six-target selfhost directory, no overlay")
    parser.add_argument("--only", choices=["isolation", "counts"], help="limit to A12 or A22")
    Trial(parser.parse_args()).execute()
