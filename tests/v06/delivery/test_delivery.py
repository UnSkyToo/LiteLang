"""Controlled release fixtures. All writes stay in a unique temporary directory."""
import json
from pathlib import Path
import sys
import tempfile
import unittest
from unittest.mock import patch
import zipfile

ROOT = Path(__file__).resolve().parents[3]
sys.path.insert(0, str(ROOT / "tools"))
import check_delivery as delivery
import release
from release06.integrity import (DRIVERS, FRONTENDS, KIT, LIBS, PROGRAMS, RECORDS, SAMPLES, TOOLS, VERSION,
                                 check_evidence, describe_file, deterministic_zip, install, inventory,
                                 read_json, toolchain)


class Delivery(unittest.TestCase):
    def setUp(self):
        release.WORK.mkdir(parents=True, exist_ok=True)
        tmp = tempfile.TemporaryDirectory(dir=release.WORK, prefix="小样 ")
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.dist = self.root / "dist"
        self.stage = self.root / "candidate-test"
        self.reports = self.stage / RECORDS
        self.reports.mkdir(parents=True)
        self.dist.mkdir()
        self.old = self.dist / "baseline.json"
        self.old.write_bytes(b"keep")
        self.raw = self.root / "trace.txt"
        self.raw.write_bytes(b"verified output\n")

    def tearDown(self):
        self.assertEqual(self.old.read_bytes(), b"keep")

    def make_tools(self):
        kit = self.root / "target/toolchain"
        for folder in ("lib", "bin", "licenses"):
            (kit / folder).mkdir(parents=True)
        runtime = self.root / "runtime"
        runtime.mkdir()
        (runtime / "core.c").write_bytes(b"source")
        for folder, names, spec in (("bin", TOOLS, "llvm"), ("lib", LIBS, "runtime")):
            rows = ["target=x86_64-pc-windows-msvc"]
            rows.append("version=20.1.8" if spec == "llvm" else "abi=lite-win64-6")
            files = [kit / folder / name for name in names]
            if folder == "bin":
                files += [kit / "licenses" / name for name in ("LLD.txt", "LLVM.txt", "THIRD-PARTY.txt")]
            for path in files:
                path.write_bytes(path.name.encode())
            if folder == "lib":
                files.append(runtime / "core.c")
            rows.extend("sha256." + p.name + "=" + describe_file(p)["sha256"] for p in files)
            (kit / folder / (spec + ".txt")).write_bytes(("\n".join(rows) + "\n").encode())
        return kit, runtime

    def test_native_libraries_and_licenses(self):
        kit, runtime = self.make_tools()
        self.assertEqual(len(toolchain(kit, runtime)), 12)
        for path in (kit / "bin/opt.exe", kit / "licenses/LLD.txt", runtime / "core.c",
                     kit / "lib/lite_gc_test.lib"):
            original = path.read_bytes()
            path.write_bytes(b"changed")
            with self.assertRaises(ValueError):
                toolchain(kit, runtime)
            path.write_bytes(original)
        (kit / "bin/python.exe").touch()
        with self.assertRaises(ValueError):
            toolchain(kit, runtime)

    def test_metadata_and_case_aliases(self):
        self.raw.write_bytes(b'{"ok":false,"ok":true}')
        with self.assertRaisesRegex(ValueError, "duplicate"):
            read_json(self.raw)
        for i, name in enumerate(("Lite.exe", "con.txt", "../a", "/a", "D:/a", "a.", "a\\b", "a:b")):
            path = self.root / str(i)
            with self.subTest(name=name), self.assertRaises(ValueError):
                deterministic_zip(path, {"lite.exe": b"seed", name: b"x"})

    def test_deterministic_archive_and_extraction(self):
        files = {"lexer.exe": b"x", "例 子/说明.txt": self.raw}
        a, b = self.root / "a.zip", self.root / "b.zip"
        deterministic_zip(a, files, checksums=True)
        deterministic_zip(b, dict(reversed(files.items())), checksums=True)
        self.assertEqual(a.read_bytes(), b.read_bytes())
        with zipfile.ZipFile(a) as archive:
            self.assertEqual(inventory(archive), set(files) | {"SHA256SUMS"})
            self.assertEqual(archive.read("SHA256SUMS"), delivery.checksum_list(archive))
            archive.extractall(self.root / "中文 路径")
        self.assertEqual((self.root / "中文 路径/例 子/说明.txt").read_bytes(), self.raw.read_bytes())

    def sample(self):
        for name in (KIT, SAMPLES):
            (self.stage / name).write_bytes(name.encode())
        baseline = dict(version=VERSION, sources_sha256="0" * 64,
                        archives={name: describe_file(self.stage / name) for name in (KIT, SAMPLES)})
        index = dict(**baseline, items={f"A{i:02d}": dict(
            status="passed", inputs="source", expected="ok", actual="ok", command="test",
            records={self.raw.name: describe_file(self.raw)}) for i in range(1, 37)})
        return baseline, index

    def test_incomplete_or_foreign_evidence(self):
        baseline, index = self.sample()
        self.assertEqual(check_evidence(index, baseline, self.root, self.stage), 1)
        for field in ("version", "sources_sha256", "archives"):
            with self.assertRaisesRegex(ValueError, field):
                check_evidence({**index, field: "old"}, baseline, self.root, self.stage)
        for state in ("failed", "timeout", "unsupported", "unstable", "diverged", "not_run"):
            index["items"]["A31"]["status"] = state
            with self.assertRaisesRegex(ValueError, "A31"):
                check_evidence(index, baseline, self.root, self.stage)
        del index["items"]["A31"]
        with self.assertRaisesRegex(ValueError, "A01-A36"):
            check_evidence(index, baseline, self.root, self.stage)

    def test_record_drift_and_escape(self):
        baseline, index = self.sample()
        self.raw.write_bytes(b"unexpected data\n")
        with self.assertRaisesRegex(ValueError, "changed record"):
            check_evidence(index, baseline, self.root, self.stage)
        index["items"]["A01"]["records"] = {"../trace.txt": describe_file(self.raw)}
        with self.assertRaisesRegex(ValueError, "unsafe"):
            check_evidence(index, baseline, self.root, self.stage)

    def test_install_conflict(self):
        self.sample()
        (self.dist / SAMPLES).write_bytes(b"prior run")
        with self.assertRaisesRegex(ValueError, "overwrite"):
            install(self.stage, self.dist)
        self.assertEqual((self.dist / SAMPLES).read_bytes(), b"prior run")
        self.assertFalse((self.dist / KIT).exists())

    def test_failed_last_rename_rolls_back_only_new_files(self):
        self.sample()
        rename = Path.rename

        def fail_reports(source, dest):
            if source == self.reports:
                raise OSError("cannot install reports")
            return rename(source, dest)

        with patch.object(Path, "rename", fail_reports), self.assertRaisesRegex(OSError, "install reports"):
            install(self.stage, self.dist)
        self.assertEqual(list(self.dist.iterdir()), [self.old])
        self.assertEqual((self.stage / KIT).read_bytes(), KIT.encode())
        self.assertEqual((self.stage / SAMPLES).read_bytes(), SAMPLES.encode())

    def test_no_publish_before_all_checks_and_receipt(self):
        baseline, index = self.sample()
        release.write_json(self.reports / "baseline.json", baseline)
        raw = self.reports / "test.json"
        raw.write_text("{}", encoding="utf8")
        for row in index["items"].values():
            row["records"] = {RECORDS + "/test.json": describe_file(raw)}
        report = dict(archives=baseline["archives"], reports={"test.json": describe_file(raw)},
                      baseline=describe_file(self.reports / "baseline.json"))
        evidence = self.root / "index.json"
        # Isolate finalization from the expensive external build and real dist.
        with (patch.multiple(release, DIST=self.dist, WORK=self.root),
              patch.multiple(delivery, ROOT=self.root, DIST=self.dist, source_files=lambda: set(),
                             check_sources=lambda files: None, check_final_docs=lambda files: None,
                             check_packages=lambda files, stage: report,
                             fingerprint=lambda files: baseline["sources_sha256"])):
            with self.assertRaisesRegex(ValueError, "A01-A36"):
                release.finalize(self.stage, evidence)
            index["items"]["A32"]["status"] = "unsupported"
            release.write_json(evidence, index)
            with self.assertRaisesRegex(ValueError, "A32"):
                release.finalize(self.stage, evidence)
            self.assertEqual(list(self.dist.iterdir()), [self.old])
            index["items"]["A32"]["status"] = "passed"
            release.write_json(evidence, index)
            release.finalize(self.stage, evidence)
            self.assertEqual(read_json(self.dist / RECORDS / "delivery.json"), delivery.receipt(self.dist, report))
            self.assertEqual({p.name for p in self.dist.iterdir()}, {self.old.name, KIT, SAMPLES, RECORDS})
            (self.dist / RECORDS / "test.json").write_bytes(b"changed")
            with self.assertRaisesRegex(ValueError, "changed record"):
                delivery.receipt(self.dist, report)

    def test_two_archives_and_report_bindings(self):
        kit, runtime = self.make_tools()
        sources = {"examples/batch.lite", "tests/fixtures/v04/controls/sample.lite",
                   *(f"selfhost/src/cmd/{name}/main.lite" for name in DRIVERS)}
        for name in sources:
            path = self.root / name
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_bytes(b"source")
        licenses = {"licenses/serde_json-1.txt": b"notice", "licenses/rust/COPYRIGHT-library.html": b"copyright"}
        payload = {"lite.exe": b"seed", "native.exe": b"native", "README.md": b"kit", **licenses,
                   **toolchain(kit, runtime), **{name: self.root / name for name in sources}}
        deterministic_zip(self.stage / KIT, payload, checksums=True)
        samples = {name + ".exe": name.encode() for name in PROGRAMS}
        deterministic_zip(self.stage / SAMPLES, samples)
        for name in delivery.REPORTS:
            (self.reports / f"{name}.json").write_bytes(b"{}")
        events = {path.name: describe_file(path) for path in self.reports.glob("*conformance.json")}
        for label, tools in (("current", DRIVERS), ("history", FRONTENDS)):
            release.write_json(self.reports / f"events-{label}.json",
                               dict(ok=True, inventory=False, targets=[*tools, "all"], reports=events))
        native = dict(native_sha256=delivery.digest(b"native"), status="passed", compared_files=5,
                      build=dict(ok=True, backend="selfhost", cache="disabled", publication="published",
                                 status="passed", sha256=dict(exe="lexer"), config=dict(locked=True, reproducible=True)),
                      lexer=dict(sha256="lexer"),
                      streams={n: {} for n in DRIVERS})
        release.write_json(self.reports / "native-rebuild.json", native)
        programs = {name: dict(build=dict(samples_ms=[1] * 5), run=dict(samples_ms=[1] * 21),
                               instances=1, text_bytes=1, objects=["gc.obj"] if name == "cycle" else [],
                               exe_bytes=len(name), sha256=delivery.digest(name.encode())) for name in PROGRAMS}
        with patch.multiple(delivery, ROOT=self.root, check_history=lambda: {}, usage=lambda: b"kit",
                            kit_sources=lambda files: {f: f for f in files}):
            baseline = dict(version=VERSION, sources_sha256=delivery.fingerprint(sources), checks=[],
                            programs=programs, checker_targets=DRIVERS, references=FRONTENDS,
                            standalone=dict(source_files=5), compiler_sha256=delivery.digest(b"seed"),
                            native_sha256=native["native_sha256"],
                            archives={n: describe_file(self.stage / n) for n in (KIT, SAMPLES)},
                            licenses={n: delivery.describe(data) for n, data in licenses.items()},
                            reports={p.name: describe_file(p) for p in self.reports.glob("*.json")})
            release.write_json(self.reports / "baseline.json", baseline)
            result = delivery.check_packages(sources, self.stage, staged=True)
            self.assertEqual(result["standalone"], list(PROGRAMS))
            with self.assertRaisesRegex(AssertionError, "failed verification"):
                delivery.check_packages(sources, self.stage)
            with zipfile.ZipFile(self.stage / SAMPLES, "a") as z:
                z.writestr("checker-reference.exe", b"not a sample")
            with self.assertRaisesRegex(AssertionError, "ZIPs"):
                delivery.check_packages(sources, self.stage, staged=True)
            baseline["archives"][SAMPLES] = describe_file(self.stage / SAMPLES)
            release.write_json(self.reports / "baseline.json", baseline)
            with self.assertRaises(AssertionError):
                delivery.check_packages(sources, self.stage, staged=True)
            (self.reports / "events-current.json").write_bytes(b"{}")
            with self.assertRaisesRegex(AssertionError, "events-current.json"):
                delivery.check_packages(sources, self.stage, staged=True)

    def test_exact_program_set(self):
        self.assertEqual(FRONTENDS, ("lexer", "parser", "resolver", "checker"))
        self.assertEqual(DRIVERS, (*FRONTENDS, "native"))
        self.assertEqual(PROGRAMS, ("add", "player", "builder", "cycle", *DRIVERS))
        self.assertEqual(set(PROGRAMS), set(release.CASES))
        self.assertEqual(release.CASES["native"], (0, "native 0.6.0\n"))

    def test_published_exe_must_be_the_same_generation(self):
        path = self.stage / "program.exe"
        path.write_bytes(b"executable")
        report = dict(output=str(path), artifacts=dict(exe=str(path)), publication="published")
        self.assertEqual(release.published_exe(report, self.stage), path)
        with self.assertRaises(AssertionError):
            release.published_exe(report, self.dist)
        with self.assertRaises(AssertionError):
            release.published_exe({**report, "publication": "superseded"}, self.stage)
        report["artifacts"]["exe"] = str(self.raw)
        with self.assertRaises(AssertionError):
            release.published_exe(report, self.stage)

    def test_reject_linked_candidate(self):
        self.sample()
        other = self.root / "unrelated"
        other.hardlink_to(self.stage / KIT)
        with self.assertRaisesRegex(ValueError, "independent ZIP"):
            install(self.stage, self.dist)
        self.assertEqual(other.read_bytes(), KIT.encode())
        self.assertEqual(list(self.dist.iterdir()), [self.old])

    def test_release_log_cannot_skip_native(self):
        with self.assertRaises(AssertionError):
            delivery.check_log([], "stale")
        with self.assertRaises(AssertionError):
            delivery.check_log([dict(exit=1)], "failed")
        logs = []

        def log(tool, args, *stdout):
            logs.append(dict(tool=str(tool), args=args, stdout=list(stdout), exit=0))

        for command in ("fmt --all -- --check", "clippy --locked --all-targets -- -D warnings",
                        "test --locked", "test --locked --all-targets -- --include-ignored",
                        "build --locked --bins --release"):
            log("cargo", command.split())
        for name in ("run", "table", "platform", "write", "process"):
            log("pwsh", ["-File", str(ROOT / f"runtime/tests/{name}.ps1")])
        log("pwsh", ["-File", str(ROOT / "tests/toolchain06/run.ps1"), "-RebuildRuntime"])
        for name in ("tests/v04_provider/check.py", "tests/v03_protocol/test_conformance.py",
                     "tests/v04_protocol/test_conformance.py", "tests/checker/bench/test_bench.py",
                     "tests/ai_v05/test_protocol.py", "tests/v06/delivery/test_delivery.py",
                     "tests/v06/events/test_events.py", "tests/v06/diff/test_diff.py",
                     "tests/v06/bootstrap/test_bootstrap.py", "tests/v06/measure/test_measure.py"):
            log("python", ["-I", str(ROOT / name)])
        for script, flag in (("history_v04", "--reports"), ("checker_conformance", "--self-test"),
                             ("checker_hand", "--self-test"), ("embed_std", "--check")):
            log("python", ["-I", str(ROOT / f"tools/{script}.py"), flag])
        log("python", ["-I", str(ROOT / "tools/check_delivery.py")],
            json.dumps(dict(repository=dict(sources_sha256="test"))))
        log(ROOT / "selfhost/.lite/native/native.exe", ["--version"], "native 0.6.0")
        project = ["--project", "selfhost/lite.toml"]
        for name in DRIVERS:
            log(ROOT / "target/release/lite.exe", ["build", *project, "--target", name, "--no-gc"])
        for target in ("all", *DRIVERS):
            scope = ["--all-targets"] if target == "all" else ["--target", target]
            targets = sorted(DRIVERS) if target == "all" else [target]
            summary = dict(targets=targets, status="ok", truncated=False, errors=0, blocked=0,
                           event="Summary", phase="check", version=1)
            log(ROOT / "selfhost/.lite/checker/checker.exe", [*project, *scope, "--no-gc", "--count-only"],
                json.dumps(summary))
        delivery.check_log(logs, "test")
        with self.assertRaisesRegex(AssertionError, "inputs differ"):
            delivery.check_log(logs, "stale")
        with self.assertRaises(ValueError):
            delivery.check_log(logs[:-1], "test")


if __name__ == "__main__":
    unittest.main(verbosity=2)
