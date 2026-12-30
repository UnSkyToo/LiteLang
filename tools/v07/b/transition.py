"""A35 external observer. Never install from an unpinned source or edit outside a fresh root."""
import argparse
import hashlib
import json
import os
import shutil
import subprocess
import time
import traceback
import zipfile
from pathlib import Path

REPO = Path(__file__).resolve().parents[3]
SWITCH = Path(__file__).with_name("switch.ps1").resolve()
OLD = "0.6.0"
NEW = "0.7.0"
OLD_ZIP = "f0fc2e008a704a830c91d7ff44cb5e1b344743d8218255e95b2f6fb86a33287c"
OLD_SUMS = "4895c3c163387d28f5ad221f10fd2d29f171dac056bedf53fecc136c2d55159e"
OLD_LOCK = "c69b223c68569e80f45b28b8099dae7837dc8ba8841055f8a8828333e3b7eeab"
BATCH = "78f31cadae8204bd71a5e1450c45cd7c7bab6522182df110fd85bd0293890d6a"
JSON = ["--json", "--json-version", "2"]
RENAME = ["rename", "batch.lite", "--offset", "518", "--to"]
BUILD = ["build", "batch.lite", "--profile", "release", "--linker", "lld", "--locked",
         "--debug", "none", "--no-cache", "--no-gc", "--reproducible", *JSON]
HOST = ("$ErrorActionPreference='Stop'; $a=ConvertFrom-Json -AsHashtable -InputObject $env:SWITCH_REQUEST; "
        "& $env:SWITCH_SCRIPT @a | ConvertTo-Json -Compress")


def require(ok, why):
    if not ok:
        raise RuntimeError(str(why))


def stale_rename(data):
    # v0.6.0 src/cli/v2.rs Failure::report. E9001 alone also covers bad
    # arguments and tool failures. The reason, not localized prose, identifies expiry.
    diagnostics = data.get("diagnostics")
    if not isinstance(diagnostics, list) or len(diagnostics) != 1:
        return False
    issue = diagnostics[0]
    return (data.get("version") == 2 and data.get("command") == "rename"
            and data.get("ok") is False and data.get("resolution") == "error"
            and "result" not in data and "applied" not in data
            and isinstance(issue, dict) and issue.get("code") == "E9001"
            and issue.get("reason") == "stale_reference" and issue.get("severity") == "error"
            and isinstance(issue.get("message"), str) and bool(issue["message"].strip())
            and "primary" in issue and issue["primary"] is None
            and issue.get("related") == [] and issue.get("suggestions") == [])


def sha(data):
    return hashlib.sha256(data).hexdigest()


def digest(file):
    with Path(file).open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def record(file, value):
    file.write_text(json.dumps(value, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")


def pin(source, expected):
    if source.is_dir():
        require(digest(source / "SHA256SUMS") == expected, "directory pin mismatch")
        return expected
    require(digest(source) == expected, "archive pin mismatch")
    with zipfile.ZipFile(source) as archive:
        return sha(archive.read("SHA256SUMS"))


def library_search(lock):
    # Match B's fixed Win64 platform without trusting a caller's LIB.
    base = Path(os.environ["ProgramFiles(x86)"])
    sdk = base / "Windows Kits/10/Lib/10.0.26100.0"
    dirs = [base / "Microsoft Visual Studio/18/BuildTools/VC/Tools/MSVC/14.52.37025/lib/x64",
            sdk / "ucrt/x64", sdk / "um/x64"]
    for line in lock.decode().splitlines():
        if line.startswith("lib."):
            name, expected = line[4:].split("=")
            file = next(d / name for d in dirs if (d / name).is_file())
            require(digest(file) == expected, name)
    return ";".join(map(str, dirs))


class Trial:
    def __init__(self, options):
        self.root = options.root
        self.store = self.root / "版本 store"
        self.pointer = self.store / "current.txt"
        self.project = self.root / "用户 project"
        self.source = self.project / "batch.lite"
        self.lock = self.project / "lite.toolchain.lock"
        self.inputs = {OLD: options.old.resolve(), NEW: options.candidate.resolve()}
        self.pins = {OLD: OLD_ZIP, NEW: options.sha256.lower()}
        self.manifests = {}
        self.shell = shutil.which("pwsh")
        self.report = dict(status="incomplete", script=digest(SWITCH), pins=self.pins,
                           inputs={k: str(v) for k, v in self.inputs.items()}, manifests=self.manifests,
                           observer=digest(__file__), commands=[], states=[], audit=False)
        self.active = None
        self.selected = None
        self.old_lock = (REPO / "bootstrap/L0.txt").read_bytes()
        require(sha(self.old_lock) == OLD_LOCK, "legacy lock changed")
        self.lib = library_search(self.old_lock)

    def state(self, name):
        files = {"pointer": self.pointer, "source": self.source, "lock": self.lock}
        self.report["states"].append(dict(name=name, active=self.active,
                                          **{key: digest(f) if f.exists() else None for key, f in files.items()}))
        record(self.root / "report.json", self.report)

    def run(self, label, command, expect=0, extra=None, structured=True):
        log = self.root / "logs" / label
        temp = log / "tmp"
        temp.mkdir(parents=True)
        args = list(map(str, command))
        system = Path(os.environ["SystemRoot"])
        env = {"SystemRoot": str(system), "PATH": str(system / "System32"), "TEMP": str(temp), "TMP": str(temp)}
        env.update(extra or {})
        before = {"argv": args, "sha256": digest(args[0]), "cwd": str(self.project),
                  "env": env, "expected": expect, "time_ns": time.time_ns()}
        record(log / "command.json", before)
        result = subprocess.run(args, cwd=self.project, input=b"", capture_output=True, timeout=300, env=env)
        (log / "stdout").write_bytes(result.stdout)
        (log / "stderr").write_bytes(result.stderr)
        record(log / "command.json", {**before, "exit": result.returncode, "end_ns": time.time_ns()})
        self.report["commands"].append(label)
        require(result.returncode == expect, (label, result.returncode, result.stdout[:700], result.stderr[:700]))
        if structured:
            require(not result.stderr, (label, result.stderr[:500]))
            return json.loads(result.stdout)
        return result

    def switch(self, label, action, version, failure=None):
        request = {"Root": str(self.store), "Action": action, "Version": version}
        if action == "Install":
            request.update(Source=str(self.inputs[version]), Sha256=self.pins[version])
        else:
            request.update(Sha256=self.manifests[version])
        before = self.pointer.read_bytes() if self.pointer.exists() else None
        response = self.run(label, [self.shell, "-NoLogo", "-NoProfile", "-NonInteractive", "-Command", HOST],
                            1 if failure else 0,
                            {"SWITCH_REQUEST": json.dumps(request), "SWITCH_SCRIPT": str(SWITCH)},
                            structured=not failure)
        after = self.pointer.read_bytes() if self.pointer.exists() else None
        if failure or action != "Select":
            require(after == before, f"{label} changed pointer")
        if failure:
            require(failure.encode() in response.stderr, (label, response.stderr[:900]))
            return
        require(response["ManifestSha256"] == self.manifests[version], label)
        directory = self.store / version
        require(Path(response["Directory"]) == directory, label)
        for role in ["Lite", "Native"]:
            file = directory / (role.lower() + ".exe")
            require(Path(response[role]) == file and response[role+"Sha256"] == digest(file), label)
        if action == "Select":
            require(after == f"{version} {self.manifests[version]}\n".encode(), label)
            self.active = version
            self.selected = None
        elif action == "Resolve":
            require(version == self.active, label)
            self.selected = response
        self.state(label)

    def activate(self, label, version):
        self.switch(label+"-select", "Select", version)
        self.switch(label+"-resolve", "Resolve", version)
        result = self.cli(label+"-version", ["--version"], structured=False)
        require(result.stdout.strip() == ("lite " + version).encode() and not result.stderr, result)

    def cli(self, name, args, expect=0, structured=True):
        # No PATH lookup, inherited LLVM overrides or fallback after an error.
        version = self.active
        require(self.selected and version == self.selected["Version"], name)
        require(version != OLD or name.startswith("rollback-"), "unexpected legacy invocation")
        require(self.pointer.read_bytes() == f"{version} {self.manifests[version]}\n".encode(), name)
        for role in ["Lite", "Native"]:
            require(digest(self.selected[role]) == self.selected[role+"Sha256"], name)
        env = {"LIB": self.lib, "LITE_TOOLCHAIN": self.selected["Toolchain"]}
        result = self.run(name, [self.selected["Lite"], *args], expect, env, structured)
        if args[0] == "build":
            backend = "seed" if self.active == OLD else "selfhost"
            require(result["backend"] == backend, f"{name}: wrong build backend")
        return result

    def reject_lock(self, label):
        before = {p for p in self.project.rglob("*.exe")}
        result = self.cli(label, BUILD, 2)
        require(result["ok"] is False and result["publication"] == "not_published"
                and not result.get("output") and before == set(self.project.rglob("*.exe")), label)
        message = result["diagnostics"][0]["message"]
        if self.active == NEW:
            require(result["stage"] == "toolchain" and "format 1" in message, message)
        else:
            require("lite.toolchain.lock" in message, message)

    def build(self, label):
        # Avoid mistaking a previous executable for a successful rebuild.
        previous = {p for p in self.project.rglob("*.exe")}
        data = self.cli(label, BUILD)
        require(data.get("ok") is True and data.get("publication") == "published", (label, data))
        row = data["outputs"][0] if data.get("outputs") else data
        file = Path(row["output"])
        if not file.is_absolute():
            file = self.project / file
        # The 0.6 driver reports a verbatim Win32 path. Bind it to the new
        # file by physical identity instead of comparing path spellings.
        fresh = [p for p in self.project.rglob("*.exe") if p not in previous and p.samefile(file)]
        require(len(fresh) == 1 and fresh[0].resolve(strict=True).is_relative_to(self.project), file)
        file = fresh[0]
        if row.get("sha256", {}).get("exe"):
            require(row["sha256"]["exe"] == digest(file), "reported executable digest")
        result = self.run(label+"-program", [file], 42, structured=False)
        require(not result.stdout and not result.stderr, label)
        self.state(label)

    def preview(self, label, to):
        prior = self.source.read_bytes()
        data = self.cli(label, [*RENAME, to, *JSON])
        result = data.get("result", data)
        require(data.get("ok") is True and result["plan_id"] and not result["applied"]
                and self.source.read_bytes() == prior, label)
        return result["plan_id"]

    def stale(self, label, to, plan):
        def protected():
            paths = (self.source, self.lock, self.project / f"lite.toolchain.lock.{OLD_LOCK}.bak", self.pointer)
            return {p.name: (p.read_bytes(), p.stat().st_ino, p.stat().st_mtime_ns) for p in paths}

        prior = protected()
        data = self.cli(label, [*RENAME, to, "--apply", "--plan-id", plan, *JSON], 2)
        require(protected() == prior, f"{label}: rejected rename modified protected inputs")
        require(stale_rename(data), (label, data))
        self.state(label)

    def faults(self):
        base = self.store / NEW
        for label, name, reason in [
                ("program", "lite.exe", "Changed member"),
                ("receipt", "SHA256SUMS", "Unapproved SHA256SUMS"),
                ("missing", "toolchain/lib/lite_rt.lib", "Missing member")]:
            file = base / name
            before = digest(file)
            saved = self.root / ("saved-" + file.name)
            file.rename(saved)
            try:
                if label != "missing":
                    file.write_bytes(saved.read_bytes() + b"!")
                self.switch("damage-"+label, "Resolve", NEW, reason)
                self.switch("reselect-"+label, "Select", NEW, reason)
                require(self.active == NEW, "implicit fallback")
            finally:
                if file.exists():
                    file.rename(self.root / ("broken-" + file.name))
                saved.rename(file)
            require(digest(file) == before, name)
        extra = base / "toolchain/bin/unlisted.exe"
        with extra.open("xb") as stream:
            stream.write(b"unexpected")
        try:
            self.switch("extra-tool", "Resolve", NEW, "Unlisted member")
        finally:
            extra.rename(self.root / "unlisted.exe")
        self.switch("restored", "Resolve", NEW)

    def exercise(self):
        original = (REPO / "examples/batch.lite").read_bytes()
        require(sha(original) == BATCH and original.count(b"limit") == 3, "unexpected batch input")
        self.project.mkdir()
        self.source.write_bytes(original)
        self.lock.write_bytes(self.old_lock)
        for version in [NEW, OLD]:
            self.manifests[version] = pin(self.inputs[version], self.pins[version])
            if version == OLD:
                require(self.manifests[OLD] == OLD_SUMS, "old manifest")
            self.switch("install-"+version, "Install", version)
        self.activate("forward", NEW)
        require(digest(self.lock) == OLD_LOCK, "activation touched lock")
        show = self.cli("migration", ["toolchain", "show", "--linker", "lld", *JSON])
        changes = show["migration"]
        require(changes["from"] == "1" and {"format", "lite", "seed"} <= set(changes["changed"]), changes)
        self.reject_lock("incompatible")
        require(digest(self.lock) == OLD_LOCK and not list(self.project.rglob("*.exe")), "L0 reused")
        updated = self.cli("upgrade", ["toolchain", "lock", "--upgrade", "--linker", "lld", *JSON])
        backup = self.project / f"lite.toolchain.lock.{OLD_LOCK}.bak"
        require(Path(updated["backup"]) == backup and digest(backup) == OLD_LOCK, "old lock not retained")
        new_lock = self.lock.read_bytes()
        fields = dict(row.split("=", 1) for row in new_lock.decode().splitlines())
        require(fields["format"] == "2" and sha(new_lock) == show["sha256"] == updated["sha256"], updated)
        for role in ("lite", "native"):
            require(fields[role] == digest(self.store / NEW / (role + ".exe")), role)
        (self.root / "forward.lock").write_bytes(new_lock)
        self.build("forward-build")
        first = self.preview("preview", "minimum")
        self.source.write_bytes(original.replace(b"limit = 20", b"limit = 21"))
        self.stale("edited-source", "minimum", first)
        self.source.write_bytes(original)
        plan = self.preview("new-preview", "minimum")
        result = self.cli("apply", [*RENAME, "minimum", "--apply", "--plan-id", plan, *JSON])
        renamed = original.replace(b"limit", b"minimum")
        require(result["result"]["applied"] and self.source.read_bytes() == renamed, "rename mismatch")
        self.stale("consumed", "minimum", plan)
        self.build("renamed-build")
        self.faults()
        forward_plan = self.preview("forward-preview", "threshold")

        # Explicit rollback phase. The previous Rust compiler may run only here.
        self.activate("rollback", OLD)
        self.switch("wrong-version", "Resolve", NEW, "Unexpected active version")
        require(self.source.read_bytes() == renamed and self.lock.read_bytes() == new_lock,
                "switch reverted user changes")
        self.reject_lock("rollback-incompatible")
        require(self.lock.read_bytes() == new_lock, "legacy changed the new lock")
        self.lock.write_bytes(backup.read_bytes())
        require(digest(self.lock) == OLD_LOCK, "original lock missing")
        self.build("rollback-build")
        self.stale("rollback-foreign-plan", "threshold", forward_plan)
        prior_plan = self.preview("rollback-preview", "threshold")
        require(self.source.read_bytes() == renamed and digest(self.lock) == OLD_LOCK, "legacy wrote source or lock")
        self.activate("again", NEW)
        require(digest(self.lock) == OLD_LOCK, "implicit second upgrade")
        self.lock.write_bytes((self.root / "forward.lock").read_bytes())
        self.stale("legacy-plan", "threshold", prior_plan)
        require(self.preview("again-preview", "threshold") != prior_plan, "tool identity not bound")
        self.build("again-build")
        self.switch("final", "Resolve", NEW)
        require(self.source.read_bytes() == renamed and self.lock.read_bytes() == new_lock, "wrong end state")
        require(digest(backup) == OLD_LOCK, "rollback backup lost")
        self.report["status"] = "passed"
        self.state("complete")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--candidate", required=True, type=Path)
    parser.add_argument("--sha256", required=True, help="approved ZIP digest or approved SHA256SUMS digest for a directory")
    parser.add_argument("--old", type=Path, default=REPO / "dist/lite-0.6.0-windows-x64.zip")
    parser.add_argument("--root", type=Path, default=REPO / "target/v07/B/transition" / str(time.time_ns()))
    options = parser.parse_args()
    options.root = options.root.resolve()
    options.root.mkdir(parents=True)
    print(options.root, flush=True)
    try:
        trial = Trial(options)
        trial.exercise()
        print(f"Passed {len(trial.report['commands'])} commands")
    except Exception:
        (options.root / "failure.txt").write_text(traceback.format_exc(), encoding="utf8")
        raise


if __name__ == "__main__":
    main()
