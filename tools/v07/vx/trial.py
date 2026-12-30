"""External judge only. Each step has its own immutable observations."""
from hashlib import sha256
import json
import os
from pathlib import Path
import subprocess
import tempfile
import time
import traceback

ROOT = Path(__file__).resolve().parents[3]
FIX = ROOT / "tests/v07/maintenance"
OLD = ROOT / "tests/v06/maintenance"
LEGACY_LITE = "2a85c2eefca999b603461b9df8492716f749917ef64220c7af4f0b24adfd24e1"
PINS = {
    OLD / "sessions.json": "ca0fddc9cc782e512b34bf74646a84e5e20b3e2c1af3c240e0442dcdc6b9815c",
    FIX / "project.json": "17ac8e38387fffbbef9fb86d16bbf94b1ee530577fb2517d57731150ab95b9e0",
    FIX / "examples.json": "ab2a2ee15976e1e8c787b59ac25a5277f0fa4ba25ec908983cca552467db5f2f",
    FIX / "sort.lite": "05a2bd1e7e0d2b27740f1f0f797c5316b42e71f29b5b3ff50cfdef2a5433d959",
    ROOT / "docs/experiments/learning-readu16le-v0.6.0.json":
        "ca95a81ebaf85c5a7ce68d393abebc2986b1593dcaee28cd6ed832ddd3685727",
    ROOT / "docs/experiments/development-session-v0.6.0.json":
        "407e494ee20b86cfcdc8df3aaeddb20bfe34c30282040d72d27690544d66e7f5",
}
PROJECT = ["--project", "lite.toml"]
ALL = [*PROJECT, "--all-targets"]


def require(ok, why):
    if not ok:
        raise ValueError(why)


def equal(actual, expected, label):
    if actual != expected or type(actual) != type(expected):
        raise ValueError(f"{label}: expected {expected!r}, got {actual!r}")


def unique(pairs):
    result = dict(pairs)
    require(len(result) == len(pairs), "duplicate JSON key")
    return result


def parse(raw):
    return json.loads(raw.decode("utf-8"), object_pairs_hook=unique)


def save(path, data):
    path.write_bytes((json.dumps(data, ensure_ascii=False, indent=2, default=str) + "\n").encode())


def digest(path):
    return sha256(path.read_bytes()).hexdigest()


def inside(cwd, name):
    path = (cwd / name.removeprefix("\\\\?\\")).resolve(strict=True)
    require(path.is_relative_to(cwd), f"external path {path}")
    return path


def sources(root, files):
    for name, text in files.items():
        path = root / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(text.encode())


def inputs(root):
    return {p.relative_to(root).as_posix(): p.read_bytes().decode() for p in sorted(root.rglob("*"))
            if p.is_file() and p.suffix in (".lite", ".toml") and ".lite" not in p.relative_to(root).parts}


def diag(doc, code, file, start, end):
    equal([d["code"] for d in doc["diagnostics"]], [code], "diagnostics")
    d = doc["diagnostics"][0]
    equal(d["primary"], dict(file=file, start=start, end=end), "primary")
    equal(doc["coverage"]["complete"], False, "error coverage")
    return d


def definition(result, name, file, start):
    symbol = result["symbol"]
    equal(symbol["name"], name, "definition")
    equal(symbol["definition"], dict(file=file, start=start, end=start + len(name.encode())), "declaration")


class Trial:
    def __init__(self, args):
        self.args = args
        self.source = args.source.resolve()
        self.lite = (args.bin / "lite.exe").resolve(strict=True)
        self.kit = args.toolchain.resolve(strict=True)
        folder = ROOT / "target/v07/VX" / args.mode
        folder.mkdir(exist_ok=True, parents=True)
        self.base = Path(tempfile.mkdtemp(dir=folder, prefix=time.strftime("%m%d-%H%M%S-")))
        print(self.base, flush=True)
        tmp = self.base / "tmp"
        tmp.mkdir()
        vc = Path("C:/Program Files (x86)/Microsoft Visual Studio/18/BuildTools/VC/Tools/MSVC/14.52.37025")
        sdk = Path("C:/Program Files (x86)/Windows Kits/10/Lib/10.0.26100.0")
        libs = [vc / "lib/x64", sdk / "ucrt/x64", sdk / "um/x64"]
        self.env = {k: os.environ[k] for k in ("SystemRoot", "WINDIR", "ProgramFiles", "ProgramFiles(x86)",
                    "ProgramData", "ComSpec", "PATH") if k in os.environ}
        self.env.update(TEMP=str(tmp), TMP=str(tmp), LITE_TOOLCHAIN=str(self.kit),
                        LITE_LINK=str(vc / "bin/Hostx64/x64/link.exe"), LIB=";".join(map(str, libs)))
        self.log = dict(mode=args.mode, rehearsal=args.legacy, source=self.source, compiler=self.lite,
                        kit=self.kit, inputs={}, cases=[], status="incomplete", historical_first_answers=False)
        self.flush()
        for path in [self.lite, *Path(__file__).parent.glob("*.py"),
                     *[self.kit / p for p in ("bin/llc.exe", "bin/opt.exe", "bin/lld-link.exe", "lib/lite_rt.lib")]]:
            self.pin(path)
        self.root = self.base / "identity"
        self.root.mkdir()
        self.row = self.log["identity"] = dict(commands=[])
        try:
            if args.legacy:
                equal(self.pin(self.lite), LEGACY_LITE, "not the packaged v0.6.0 executable")
            actual = self.invoke(self.root, [self.lite, "--version"])
            version = b"lite 0.6.0\n" if args.legacy else b"lite 0.7.0\n"
            equal(actual, (0, version, b""), "wrong candidate or rehearsal version")
        except Exception as exc:
            self.log["first_difference"] = dict(case="identity", message=str(exc))
            raise
        finally:
            self.flush()

    def pin(self, path):
        value = digest(path)
        if path in PINS:
            equal(value, PINS[path], "altered fixture " + str(path))
        equal(value, self.log["inputs"].setdefault(str(path), value), str(path))
        return value

    def read(self, path):
        self.pin(path)
        return path.read_bytes()

    def flush(self):
        save(self.base / "report.json", self.log)

    def step(self, group, case):
        self.root = self.base / case.__name__
        self.root.mkdir()
        self.row = dict(group=group, case=case.__name__, commands=[], status="incomplete")
        self.log["cases"].append(self.row)
        self.flush()
        try:
            self.row["observations"] = case(self)
            self.row["status"] = "passed"
        except Exception as exc:
            message = f"{type(exc).__name__}: {exc}"
            self.log.setdefault("first_difference", dict(case=case.__name__, message=message))
            self.row.update(status="failed" if isinstance(exc, ValueError) else "incomplete",
                            difference=message, traceback=traceback.format_exc())
        print(group, case.__name__, self.row["status"], self.row.get("difference", "")[:360], flush=True)
        self.flush()

    def finish(self):
        for name in self.log["inputs"]:
            self.pin(Path(name))
        groups = {}
        for row in self.log["cases"]:
            group = row["group"]
            groups[group] = groups.get(group, True) and row["status"] == "passed"
        self.log.update(groups=groups, status="passed" if all(groups.values()) else "differences")
        self.flush()
        # A failed experiment is visible separately. G triages any P0 mismatch.
        return int(not groups.get("a26", all(groups.values())))

    def invoke(self, cwd, argv, *, timeout=90, during=None):
        self.pin(self.lite)
        calls = self.row["commands"]
        record = self.root / "raw" / f"{len(calls):03d}"
        record.mkdir(parents=True)
        save(record / "sources.json", inputs(cwd))
        cmd = list(map(str, argv))
        row = dict(argv=cmd, tool=digest(Path(cmd[0])), cwd=cwd, raw=record, exit=None)
        calls.append(row)
        save(record / "command.json", row)
        start = time.perf_counter_ns()
        with (record / "stdout").open("xb") as out, (record / "stderr").open("xb") as err:
            with subprocess.Popen(cmd, cwd=cwd, env=self.env, stdin=subprocess.DEVNULL,
                                  stdout=out, stderr=err) as process:
                try:
                    if during:
                        during(process, record)
                    process.wait(timeout=timeout)
                finally:
                    if process.poll() is None:
                        process.kill()
                        process.wait()
                    row.update(exit=process.returncode, pid=process.pid, elapsed_ns=time.perf_counter_ns() - start)
                    save(record / "command.json", row)
        for name in ("stdout", "stderr", "sources.json"):
            row[name] = digest(record / name)
        save(record / "command.json", row)
        return row["exit"], (record / "stdout").read_bytes(), (record / "stderr").read_bytes()

    def cli(self, cwd, *args, code=0, during=None):
        rc, out, err = self.invoke(cwd, [self.lite, *args, "--json", "--json-version", "2"], during=during)
        equal(err, b"", "tool stderr")
        require(rc in (code if isinstance(code, tuple) else (code,)), f"{args} exit {rc}, expected {code}")
        doc = parse(out)
        if "--max-bytes" in args:
            require(out.endswith(b"\n") and len(out) <= int(args[args.index("--max-bytes") + 1]),
                    "UTF-8 budget including LF")
        equal(doc["version"], 2, "protocol")
        equal(doc["ok"], rc == 0, "status")
        if args[0] == "build":
            if not self.args.legacy:
                equal(doc["backend"], "selfhost", "candidate backend")
        elif rc != 2:
            equal(doc["page"]["truncated"], False, "incomplete page")
        return doc

    def build(self, cwd, *entry, profile="dev"):
        doc = self.cli(cwd, "build", *entry, "--no-cache", "--no-gc", "--profile", profile,
                       "--linker", "lld", "--debug", "none")
        equal(doc["publication"], "published", "build")
        if "--all-targets" not in entry:
            active = parse(inside(cwd, doc["manifest"]).read_bytes())
            equal(active["generation"], doc["generation"], "generation")
            row, = active["outputs"]
            equal(row["output"], doc["output"], "published path")
            return row
        return doc

    def execute(self, cwd, doc, code, out="", err="", args=()):
        exe = inside(cwd, doc["output"])
        require(exe.is_relative_to(cwd) and exe.suffix == ".exe", "foreign output")
        if "sha256" in doc:
            equal(exe, inside(cwd, doc["artifacts"]["exe"]), "artifact")
            equal(digest(exe), doc["sha256"]["exe"], "output identity")
        else:
            equal(digest(exe), doc["files"][exe.name]["id"], "legacy output identity")
        result = self.invoke(cwd, [exe, *args], timeout=10)
        equal(result, (code, out.encode(), err.encode()), "program exit/stdout/stderr")
