//! Windows seed build boundary tests. Preserve each private run for replay.
#![cfg(all(windows, target_arch = "x86_64"))]

use serde_json::Value;
use std::fs::{self, OpenOptions};
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

fn fixture(name: &str, source: &str) -> PathBuf {
    let id = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("target/v06/native")
        .join(format!("{}-{id}-{name} 中文", std::process::id()));
    fs::create_dir_all(&root).unwrap();
    fs::write(root.join("main.lite"), source).unwrap();
    eprintln!("{}", root.display());
    root
}

fn build(root: &Path, name: &str, flags: &[&str], status: i32) -> Value {
    let out = Command::new(env!("CARGO_BIN_EXE_lite"))
        .current_dir(root)
        .env("LITE_PYTHON", root.join("missing-python.exe"))
        .env("CL", "/invalid-option")
        .env("LINK", "/OUT:wrong.exe")
        .args(["build", "main.lite", "--json"])
        .args(flags)
        .output()
        .unwrap();
    fs::write(root.join(format!("{name}.json")), &out.stdout).unwrap();
    assert_eq!(
        out.status.code(),
        Some(status),
        "{} {out:?}",
        root.display()
    );
    assert!(out.stderr.is_empty(), "{out:?}");
    let result: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(result["ok"], status == 0);
    result
}

fn artifact(row: &Value, key: &str) -> Vec<u8> {
    fs::read(row["artifacts"][key].as_str().unwrap()).unwrap()
}

#[test]
#[ignore = "requires LLVM and MSVC"]
fn manifest_failure_keeps_executable_and_restores_previous_sidecars() {
    let root = fixture("rollback", "int Main() { return 42; }\n");
    let status = build(&root, "initial", &[], 0);
    assert_eq!(status["output"], "main.exe");
    let dir = root.join(".lite/main");
    let exe = root.join("main.exe");
    let manifest = dir.join("instances.json");
    let before = || {
        [
            "program.ll",
            "program.obj",
            "program.map",
            "native.json",
            "instances.json",
        ]
        .map(|file| fs::read(dir.join(file)).unwrap())
    };
    let files = before();
    let bytes = fs::read(&exe).unwrap();
    assert_eq!(
        serde_json::from_slice::<Value>(&files[4]).unwrap(),
        status["instances"]
    );
    fs::write(root.join("main.lite"), "int Main() { return 43; }\n").unwrap();
    let blocker = OpenOptions::new()
        .read(true)
        .share_mode(1)
        .open(&manifest)
        .unwrap();
    let error = build(&root, "manifest-locked", &[], 2);
    assert!(error.to_string().contains("instances.json"), "{error}");
    assert_eq!(fs::read(&exe).unwrap(), bytes);
    assert_eq!(before(), files);
    assert_eq!(Command::new(&exe).status().unwrap().code(), Some(42));
    drop(blocker);
    let blocker = OpenOptions::new()
        .read(true)
        .share_mode(1)
        .open(&exe)
        .unwrap();
    build(&root, "exe-locked", &[], 2);
    assert_eq!(fs::read(&exe).unwrap(), bytes);
    assert_eq!(before(), files);
    drop(blocker);
    let alias = root.join("external.json");
    fs::hard_link(&manifest, &alias).unwrap();
    build(&root, "hard-link", &[], 2);
    assert_eq!(fs::read(&exe).unwrap(), bytes);
    assert_eq!(fs::read(&alias).unwrap(), files[4]);
    fs::remove_file(&alias).unwrap();
    let lock = fs::File::open(dir.join("native.lock")).unwrap();
    lock.try_lock().unwrap();
    build(&root, "concurrent", &[], 2);
    assert_eq!(before(), files);
    drop(lock);
    fs::rename(&manifest, dir.join("previous.json")).unwrap();
    fs::create_dir(&manifest).unwrap();
    build(&root, "manifest-directory", &[], 2);
    assert_eq!(fs::read(&exe).unwrap(), bytes);
    fs::remove_dir(&manifest).unwrap();
    build(&root, "retry", &[], 0);
    assert_eq!(Command::new(&exe).status().unwrap().code(), Some(43));
}

#[test]
#[ignore = "requires LLVM and MSVC"]
fn optimized_trap_can_remove_unreachable_probe_but_not_the_diagnostic() {
    let root = fixture(
        "trap",
        "int Zero() { return 0; } int Main() { return 1 / Zero(); }\n",
    );
    let row = build(
        &root,
        "trap",
        &[
            "--profile",
            "release",
            "--test-runtime",
            "--why",
            "--no-cache",
        ],
        0,
    );
    assert_eq!(row["phases"][1]["evidence"]["verified_report"], false);
    let out = Command::new(row["output"].as_str().unwrap())
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    assert!(out.stdout.is_empty());
    assert_eq!(
        String::from_utf8(out.stderr).unwrap().trim_end(),
        "lite: main.lite:1:46: division by zero"
    );
}

#[test]
#[ignore = "requires LLVM, MSVC and LLD"]
fn real_linkers_profiles_pdb_and_reproducible_pe() {
    let source = "int Main(List<string> args) { print(\"hello\"); return args.Count + 41; }\n";
    for linker in ["msvc", "lld"] {
        let mut reference = None;
        for (optimize, passes, level) in [
            ("fast-build", "verify,verify", 0),
            ("size", "verify,default<Oz>,verify", 2),
            ("speed", "verify,default<O2>,verify", 2),
            ("speed", "verify,default<O2>,verify", 2),
        ] {
            let root = fixture(&format!("{linker}-{optimize}"), source);
            let row = build(
                &root,
                "build",
                &[
                    "--optimize",
                    optimize,
                    "--debug",
                    "lines",
                    "--linker",
                    linker,
                    "--no-gc",
                    "--why",
                    "--no-cache",
                    "--reproducible",
                ],
                0,
            );
            let obj = &row["phases"][1]["evidence"];
            let link = &row["phases"][2]["evidence"];
            assert_eq!(obj["pipeline"], passes);
            assert_eq!(obj["machine_level"], level);
            assert_eq!(obj["coff"]["entry"], "wmain");
            assert!(obj["coff"]["relocations"].as_u64().unwrap() > 0);
            assert!(obj["coff"]["line_tables"].as_u64().unwrap() > 0);
            assert!(
                link["link"]["argv"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|a| a == "/Brepro")
            );
            assert_eq!(
                link["image"]["pdb"]["guid_le"].as_array().unwrap().len(),
                16
            );
            assert!(artifact(&row, "pdb").starts_with(b"Microsoft C/C++ MSF"));
            assert!(!String::from_utf8_lossy(&artifact(&row, "map")).contains("lite_gc_"));
            let result = Command::new(row["output"].as_str().unwrap())
                .arg("x")
                .output()
                .unwrap();
            assert_eq!(result.status.code(), Some(42));
            assert_eq!(
                String::from_utf8(result.stdout)
                    .unwrap()
                    .replace("\r\n", "\n"),
                "hello\n"
            );
            assert!(result.stderr.is_empty());
            if optimize == "speed" {
                let files = ["ir", "object", "exe"].map(|key| artifact(&row, key));
                if let Some(prev) = reference.as_ref() {
                    assert!(&files == prev, "{linker} raw artifact mismatch");
                }
                reference = Some(files);
            }
        }
    }
}

#[test]
#[ignore = "requires LLVM and MSVC"]
fn gc_and_probe_archives_follow_the_checked_program() {
    for (gc, source) in [
        (false, "int Main() { return 0; }\n"),
        (true, include_str!("../examples/cycle.lite")),
    ] {
        let root = fixture(if gc { "tracing" } else { "plain" }, source);
        for probe in [false, true] {
            let mut flags = vec!["--profile", "release", "--why", "--no-cache"];
            if probe {
                flags.push("--test-runtime");
            }
            let row = build(&root, if probe { "probe" } else { "normal" }, &flags, 0);
            let link = &row["phases"][2]["evidence"];
            let argv = link["link"]["argv"].as_array().unwrap();
            let suffix = if probe { "_test.lib" } else { ".lib" };
            for (lib, expected) in [("lite_rt", true), ("lite_gc", gc)] {
                let name = format!("{lib}{suffix}");
                assert_eq!(
                    argv.iter().any(|s| s.as_str().unwrap().ends_with(&name)),
                    expected
                );
            }
            assert_eq!(
                String::from_utf8_lossy(&artifact(&row, "map")).contains("lite_gc_"),
                gc
            );
            let out = Command::new(row["output"].as_str().unwrap())
                .output()
                .unwrap();
            assert_eq!(out.status.code(), Some(0));
            assert!(out.stdout.is_empty());
            let log = String::from_utf8(out.stderr).unwrap();
            assert_eq!(log.contains("lite:alloc calls="), probe);
            assert_eq!(log.contains("lite:gc live=0"), gc && probe);
            if !probe {
                assert!(log.is_empty());
            }
        }
    }
}
