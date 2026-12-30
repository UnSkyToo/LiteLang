"""Independent, append-only run directories. No bootstrap inputs are produced here."""
from hashlib import file_digest, sha256
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import time
import traceback
from zipfile import ZipFile

ROOT = Path(__file__).resolve().parents[3]
OUT = ROOT / "target/v07/V"
FIX = ROOT / "tests/v07/oracle"
REPORTS = ROOT / "dist/reports-0.6.0"
BASE = ROOT / "target/v07/G/baseline/0001/5593cf4.zip"
REV = "5593cf467698a181062b552895796ebcf121ed67"
TREE = "2b53a06d453a437ca124f609be8b29fc4d1eb7a0964ef777a1e0a94f3db7da7e"
OLD = ("lexer", "parser", "resolver", "checker", "native")
ALL = (*OLD, "lite")
PINS = {
    FIX / "minimum.lite": "4b3fd4d27fa2938a8d2a579aad3cbbaf1a3d774f61c8f43bdc47b38a0a3cada3",
    FIX / "with.lite": "1c6acb5c929d27cfa5ec74d6034ed2a5d4802570178f611f6bacdb3e827dd32d",
    FIX / "boundaries.json": "4c25a59c39a26ef822aee780997dddacddc5b79397bbd66396628bcda3b7138d",
    FIX / "numeric.json": "39c209e0d4d87dffe0f280e9e0eed3ce3f4eb16f5c84d18e6d1899e3a0c9b3b9",
    FIX / "numeric.lite": "1064589ee302fd197df64f1528476330fddbe30ecf3861fea208e64735733ca5",
    REPORTS / "baseline.json": "96a79f883f8f9fdcce7c356b1cf72b487108abc10063b2ebf09dcd6df40754c2",
    REPORTS / "evidence.json": "92484ab033c8cad11b43b730511895343f506d4de32be6a3c92dc6a86278ca32",
    REPORTS / "delivery.json": "16273191a9e9d3a9c71d760d346c84203d1f36e2ab2938c7781472853aa0b69f",
    ROOT / "docs/experiments/kickoff-inputs-v0.6.0.json":
        "9c657cf1e8c60a6ee052be2824be814b0c4d57001590e9155c7044f6c8192fa2",
}


def require(ok, why):
    if not ok:
        raise ValueError(why)


def digest(path):
    with path.open("rb") as f:
        return file_digest(f, "sha256").hexdigest()


def load(path):
    return json.loads(path.read_bytes())


def save(path, value):
    path.write_bytes((json.dumps(value, ensure_ascii=False, indent=2, default=str) + "\n").encode())


def platform():
    vc = Path("C:/Program Files (x86)/Microsoft Visual Studio/18/BuildTools/VC/Tools/MSVC/14.52.37025")
    sdk = Path("C:/Program Files (x86)/Windows Kits/10/Lib/10.0.26100.0")
    return vc / "bin/Hostx64/x64/link.exe", [vc / "lib/x64", sdk / "ucrt/x64", sdk / "um/x64"]


class Audit:
    def __init__(self, args):
        self.args = args
        parent = OUT / ("eq" if args.mode == "equivalent" else args.mode)
        parent.mkdir(parents=True, exist_ok=True)
        prefix = "" if args.mode == "equivalent" else time.strftime("%m%d-%H%M%S-")
        self.work = Path(tempfile.mkdtemp(dir=parent, prefix=prefix))
        print(self.work, flush=True)
        self.suite = self.work / "suite"
        self.bin = args.bin or self.work / "old"
        self.env = {k: os.environ[k] for k in ("SystemRoot", "WINDIR", "ProgramFiles",
                    "ProgramFiles(x86)", "ProgramData", "ComSpec", "PATH") if k in os.environ}
        linker, libs = platform()
        tmp = self.work / "tmp"
        tmp.mkdir()
        sdk = libs[1].parents[3] / "Include" / libs[1].parents[1].name
        includes = [libs[0].parents[1] / "include", *(sdk / d for d in ("ucrt", "shared", "um"))]
        self.env.update(TEMP=str(tmp), TMP=str(tmp), LITE_TOOLCHAIN=str(args.toolchain),
                        LITE_LINK=str(linker), LIB=";".join(map(str, libs)),
                        INCLUDE=";".join(map(str, includes)), PATH=str(linker.parent) + ";" + os.environ["PATH"])
        self.log = dict(mode=args.mode, argv=[sys.executable, "-I", "-B", *sys.argv],
                        options=vars(args), status="incomplete", inputs={}, steps=[], commands=[],
                        environment={k: self.env[k] for k in ("LIB", "INCLUDE", "LITE_LINK", "LITE_TOOLCHAIN")})
        self.flush()

    def flush(self):
        save(self.work / "report.json", self.log)

    def pin(self, path, want=None):
        got = digest(path)
        frozen = self.log["inputs"].setdefault(str(path), got)
        require(got == frozen and (want is None or want == got), f"identity mismatch {path}: {got}")
        return got

    def prepare(self):
        for path, want in PINS.items():
            self.pin(path, want)
        for path in Path(__file__).parent.glob("*.py"):
            self.pin(path)
        for path in (self.args.toolchain / "bin").glob("*.exe"):
            self.pin(path)
        for path in (self.args.toolchain / "lib").glob("*.lib"):
            self.pin(path)
        self.pin(Path(sys.executable))
        # Hash uncompressed members in git archive order, including original fixtures and tools.
        tree = sha256()
        with ZipFile(self.args.archive) as src:
            require(src.comment.decode() == REV, "wrong starting revision")
            for i in src.infolist():
                if not i.is_dir():
                    tree.update(i.filename.encode() + b"\0" + sha256(src.read(i)).digest())
            require(tree.hexdigest() == TREE, "wrong starting tree")
            for name in src.namelist():
                if name.startswith(("tests/", "examples/", "tools/", "selfhost/", "std/", "runtime/",
                                    "src/", ".cargo/")) or name in ("Cargo.lock", "Cargo.toml"):
                    src.extract(name, self.suite)
        self.log.update(revision=REV, tree=TREE)
        self.pin(self.args.archive)
        self.release = load(REPORTS / "baseline.json")
        for folder, field in ((REPORTS, "reports"), (ROOT / "dist", "archives")):
            for name, identity in self.release[field].items():
                self.pin(folder / name, identity["sha256"])
                require((folder / name).stat().st_size == identity["bytes"], name)
        sys.path.insert(0, str(self.suite / "tools"))
        self.flush()

    def exe(self, name):
        path = self.bin / (name + ".exe")
        self.pin(path)
        return path

    def call(self, label, argv, cwd=None, data=b"", timeout=300, env=None):
        cwd = cwd or self.suite
        folder = self.work / "raw" / label
        folder.mkdir(parents=True)
        path = Path(argv[0])
        row = dict(label=label, argv=list(map(str, argv)), cwd=str(cwd), timeout=timeout,
                   tool=self.pin(path), exit=None)
        self.log["commands"].append(row)
        save(folder / "command.json", row)
        (folder / "stdin").write_bytes(data)
        start = time.monotonic()
        try:
            with (folder / "stdout").open("xb") as out, (folder / "stderr").open("xb") as err:
                proc = subprocess.run(row["argv"], input=data, stdout=out, stderr=err, cwd=cwd,
                                      timeout=timeout, env=env or self.env)
                row["exit"] = proc.returncode
        finally:
            row["seconds"] = round(time.monotonic() - start, 3)
            for f in ("stdout", "stderr"):
                row[f] = digest(folder / f)
            save(folder / "command.json", row)
            self.flush()
        return row["exit"], folder / "stdout", folder / "stderr"

    def step(self, name, task):
        row = dict(name=name, status="incomplete")
        self.log["steps"].append(row)
        self.flush()
        try:
            row.update(result=task(), status="passed")
        except Exception as exc:
            row.update(difference=str(exc), trace=traceback.format_exc())
            if isinstance(exc, ValueError):
                row["status"] = "failed"
            if isinstance(exc, subprocess.TimeoutExpired):
                row["status"] = "timeout"
            self.log.setdefault("first_difference", dict(name=name, message=str(exc)))
        print(name, row["status"], row.get("difference", "")[:300], flush=True)
        self.flush()
        return row["status"] == "passed"

    def recheck(self):
        for path, want in self.log["inputs"].items():
            self.pin(Path(path), want)

    def reference_env(self):
        # Only the isolated Rust clients and historical Rust tasks need these paths.
        names = ("USERPROFILE", "LOCALAPPDATA", "APPDATA", "CARGO_HOME", "RUSTUP_HOME", "HOMEDRIVE", "HOMEPATH")
        return dict(self.env, **{k: os.environ[k] for k in names if k in os.environ},
                    CARGO_BUILD_JOBS="2", RUST_TEST_THREADS="2", CARGO_NET_OFFLINE="true")

    def finish(self):
        steps = self.log["steps"]
        require(steps and len({r["name"] for r in steps}) == len(steps), "missing or duplicate step")
        self.log["status"] = next((r["status"] for r in steps if r["status"] != "passed"), "passed")
        self.flush()
        return {"passed": 0, "failed": 1}.get(self.log["status"], 2)
