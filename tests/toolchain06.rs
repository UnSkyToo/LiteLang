//! Pure CLI checks run offline. Use --include-ignored for the real Windows kit.
#![cfg(all(windows, target_arch = "x86_64"))]

use serde_json::Value;
use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use std::process::Command;

const SEED: &str = env!("CARGO_BIN_EXE_lite");
const LOCK: &str = "lite.toolchain.lock";

struct Case(PathBuf);
impl Case {
    fn new(name: &str) -> Self {
        let parent = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target/v06/toolchain");
        fs::create_dir_all(&parent).unwrap();
        let path = parent.join(format!(
            "{} {name} 中文 {}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&path).unwrap();
        fs::write(path.join("main.lite"), "int Main() { return 42; }\n").unwrap();
        Self(path)
    }

    fn cmd(&self, args: &[&str]) -> Command {
        let mut cmd = Command::new(SEED);
        cmd.current_dir(&self.0).args(args).arg("--json");
        for var in ["LITE_OPT", "LITE_LLC", "LITE_NATIVE", "LITE_LLD"] {
            cmd.env_remove(var);
        }
        cmd.env("LITE_PYTHON", self.0.join("forbidden.exe"))
            .env("LITE_TEST_SENTINEL", "do-not-log-this-environment-value");
        cmd
    }
    fn tool(&self, action: &str) -> Command {
        self.cmd(&["toolchain", action])
    }
    fn plan(&self) -> Command {
        self.cmd(&["build", "main.lite", "--plan", "--locked"])
    }
}

impl Drop for Case {
    fn drop(&mut self) {
        if std::thread::panicking() {
            eprintln!("retained {}", self.0.display())
        } else {
            fs::remove_dir_all(&self.0).unwrap()
        }
    }
}

#[track_caller]
fn run(command: &mut Command, status: i32) -> Value {
    let out = command.output().unwrap();
    assert_eq!(out.status.code(), Some(status), "{out:?}");
    assert!(out.stderr.is_empty(), "{out:?}");
    assert!(out.stdout.ends_with(b"\n"));
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(!text.contains("do-not-log-this-environment-value"));
    let value: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(value["version"], 2, "{text}");
    assert_eq!(value["ok"], status == 0, "{text}");
    value
}

fn reason(value: &Value) -> &str {
    value["diagnostics"][0]["message"].as_str().unwrap()
}

#[test]
fn offline_discovery_reports_unknown_and_never_creates_output() {
    let case = Case::new("offline");
    let absent = case.0.join("not installed");
    let unknown = run(
        case.cmd(&["build", "main.lite", "--plan"])
            .env("LITE_TOOLCHAIN", &absent),
        0,
    );
    assert_eq!(unknown["tools"]["base"]["status"], "unknown");
    let show = run(case.tool("show").env("LITE_TOOLCHAIN", &absent), 2);
    assert!(reason(&show).contains("LITE_TOOLCHAIN"));
    let blocked = run(
        case.tool("lock")
            .env("LITE_TOOLCHAIN", &absent)
            .env("LITE_OPT", case.0.join("missing.exe")),
        2,
    );
    assert!(reason(&blocked).contains("LITE_OPT"));
    assert_eq!(fs::read_dir(&case.0).unwrap().count(), 1);
}

#[test]
fn conflicting_flags_and_malformed_manifest_do_not_replace_a_lock() {
    let case = Case::new("conflict");
    fs::write(
        case.0.join("lite.toml"),
        "[build]\nplatform = \"invalid\"\n",
    )
    .unwrap();
    fs::write(case.0.join(LOCK), "keep").unwrap();
    for args in [
        &["--json-version", "1"][..],
        &["--linker", "lld", "--linker", "msvc"],
        &["--cursor", "bad"],
        &["--project", "lite.toml"],
        &["--unknown"],
    ] {
        run(case.tool("lock").args(args), 2);
        assert_eq!(fs::read(case.0.join(LOCK)).unwrap(), b"keep");
    }
}

#[test]
fn selected_tool_must_match_metadata_and_executable_format() {
    let case = Case::new("metadata");
    let bin = case.0.join("bin");
    fs::create_dir(&bin).unwrap();
    let path = bin.join("opt.exe");
    // A valid AMD64 executable, but not the selected optimizer.
    fs::copy(SEED, &path).unwrap();
    let info = format!(
        "target=x86_64-pc-windows-msvc\nversion=20.1.8\nsha256.opt.exe={}\n",
        "0".repeat(64)
    );
    for (metadata, expected) in [
        (info.clone(), "sha256.opt.exe"),
        (info.replace("20.1.8", "19.0.0"), "version"),
        (info.replace("x86_64", "arm64"), "target"),
        (format!("{info}version=20.1.8\n"), "重复"),
    ] {
        fs::write(bin.join("llvm.txt"), metadata).unwrap();
        let value = run(case.tool("show").env("LITE_TOOLCHAIN", &case.0), 2);
        assert!(reason(&value).contains(expected), "{value}");
    }
    fs::write(&path, "not a PE").unwrap();
    let bad = run(case.tool("show").env("LITE_TOOLCHAIN", &case.0), 2);
    assert!(reason(&bad).contains("Windows x64"));
    assert!(!case.0.join(LOCK).exists());
}

fn sha(data: &[u8]) -> String {
    lite::fingerprint(data)
        .unwrap()
        .strip_prefix("sha256:")
        .unwrap()
        .into()
}

#[test]
#[ignore = "prepared Windows x64 LLVM, runtime, MSVC and SDK"]
fn portable_inventory_matches_the_selected_bytes_and_rejects_old_bindings() {
    let case = Case::new("portable");
    let project = case.0.join("project");
    fs::create_dir(&project).unwrap();
    fs::write(
        project.join("lite.toml"),
        include_str!("v06/lock/project.toml"),
    )
    .unwrap();
    let full = run(
        case.tool("show")
            .args(["--project", "project/lite.toml", "--max-bytes", "65536"]),
        0,
    );
    assert_eq!(full["configuration"]["release"], "size");
    assert_eq!(full["page"]["complete"], true);
    assert!(!project.join(LOCK).exists());
    let report = run(
        case.tool("lock").args(["--project", "project/lite.toml"]),
        0,
    );
    let raw = fs::read_to_string(project.join(LOCK)).unwrap();
    assert!(raw.ends_with('\n') && !raw.contains(['\r', '\\', '/']));
    assert_eq!(sha(raw.as_bytes()), report["sha256"]);
    assert_eq!(full["sha256"], report["sha256"]);
    let entries: BTreeMap<_, _> = raw.lines().map(|s| s.split_once('=').unwrap()).collect();
    assert_eq!(entries.len(), raw.lines().count());
    for line in include_str!("v06/lock/required.txt").lines() {
        if let Some((name, expected)) = line.split_once('=') {
            assert_eq!(entries[name], expected);
        } else {
            assert_eq!(entries[line].len(), 64);
        }
    }
    for (name, value) in full["files"].as_object().unwrap() {
        let bytes = fs::read(value["path"].as_str().unwrap()).unwrap();
        assert_eq!(entries[name.as_str()], sha(&bytes), "{name}");
    }
    // This executable is the historical Rust reference. Preserve the old
    // inventory assertion against the raw v0.7.0 inputs, also pinned by L0.
    // The candidate's actual modules are checked separately in v08/baseline.
    assert_eq!(
        entries["std"],
        "401f6a97f7e9c155754ae94c8c07becee0b036a073609d6b10286463e16eefcc"
    );
    let mut modules =
        fs::read_dir(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/v07/std"))
            .unwrap()
            .map(|item| item.unwrap().path())
            .filter(|p| {
                p.extension().is_some_and(|s| s == "lite") && p.file_stem().unwrap() != "option"
            })
            .collect::<Vec<_>>();
    assert_eq!(modules.len(), 8);
    modules.sort();
    assert_eq!(
        entries["std"],
        sha(&modules
            .iter()
            .flat_map(|path| fs::read(path).unwrap())
            .collect::<Vec<_>>())
    );
    // Change the lock directory and discovery source only.
    let llc = full["files"]["llc"]["path"].as_str().unwrap();
    run(case.tool("lock").env("LITE_LLC", llc), 0);
    assert_eq!(fs::read_to_string(case.0.join(LOCK)).unwrap(), raw);
    let bad = run(case.tool("lock").env("LITE_LLC", SEED), 2);
    assert!(reason(&bad).contains("LITE_LLC"));
    assert_eq!(fs::read_to_string(case.0.join(LOCK)).unwrap(), raw);
}

#[test]
#[ignore = "prepared Windows x64 LLVM, runtime, MSVC and SDK"]
fn pages_account_for_lf_and_linker_changes_do_not_invalidate_objects() {
    let case = Case::new("page");
    let first = run(&mut case.tool("show"), 0);
    assert!(first.to_string().len() < 4096);
    let files = &first["files"];
    for key in ["opt", "llc", "link", "seed"] {
        assert!(files[key]["path"].is_string())
    }
    let cursor = first["page"]["next"].as_str().unwrap();
    let next = run(case.tool("show").args(["--cursor", cursor]), 0);
    assert_eq!(next["page"]["start"], files.as_object().unwrap().len());
    run(case.tool("show").args(["--max-bytes", "64"]), 2);
    run(
        case.tool("show")
            .args(["--linker", "lld", "--cursor", cursor]),
        2,
    );
    let other = run(case.tool("show").args(["--linker", "lld"]), 0);
    for key in ["llc", "opt", "seed"] {
        assert_eq!(first["identities"][key], other["identities"][key]);
    }
    assert_ne!(first["identities"]["link"], other["identities"]["link"]);
    assert!(!case.0.join(LOCK).exists());
}

#[test]
#[ignore = "prepared Windows x64 LLVM, runtime, MSVC and SDK"]
fn locked_plan_checks_selected_inputs_only() {
    let case = Case::new("lock");
    assert!(reason(&run(&mut case.plan(), 2)).contains(LOCK));
    run(&mut case.tool("lock"), 0);
    let file = case.0.join(LOCK);
    let text = fs::read_to_string(&file).unwrap();
    let change = |key: &str| {
        text.lines()
            .map(|line| {
                if line.split_once('=').unwrap().0 == key {
                    format!("{key}={}\n", "0".repeat(64))
                } else {
                    format!("{line}\n")
                }
            })
            .collect::<String>()
    };
    run(&mut case.plan(), 0);
    for key in [
        "seed",
        "std",
        "opt",
        "llc",
        "link",
        "rt",
        "lib.libcmt.lib",
        "lib.uuid.lib",
        "dep.link.msvcp140.dll",
    ] {
        fs::write(&file, change(key)).unwrap();
        let err = run(&mut case.plan(), 2);
        assert!(reason(&err).contains(key), "{err}");
    }
    for malformed in [
        format!("{text}format=1\n"),
        text.replace("win64-6", "win64-5"),
        format!("{text}unknown=1\n"),
        text.trim_end().to_string(),
        text.replace('\n', "\r\n"),
    ] {
        fs::write(&file, malformed).unwrap();
        run(&mut case.plan(), 2);
    }
    fs::write(&file, change("gc")).unwrap();
    run(&mut case.plan(), 0);
    fs::write(&file, change("rt_test")).unwrap();
    run(&mut case.plan(), 0);
    run(case.plan().arg("--test-runtime"), 2);
    fs::write(&file, change("llc")).unwrap();
    run(
        case.plan()
            .args(["--emit", "llvm-ir"])
            .env("LITE_LLC", case.0.join("missing.exe")),
        0,
    );
    assert!(!case.0.join(".lite").exists());
}

#[test]
#[ignore = "prepared Windows x64 LLVM, runtime, MSVC and SDK"]
fn library_search_uses_first_match_and_locks_content_even_at_same_mtime() {
    let case = Case::new("sdk");
    run(&mut case.tool("lock"), 0);
    let full = run(case.tool("show").args(["--max-bytes", "65536"]), 0);
    let files = &full["files"];
    let mut dirs = vec![case.0.clone()];
    for (key, item) in files.as_object().unwrap() {
        if key.starts_with("lib.") {
            let dir = PathBuf::from(item["path"].as_str().unwrap())
                .parent()
                .unwrap()
                .to_path_buf();
            if !dirs.contains(&dir) {
                dirs.push(dir)
            }
        }
    }
    let lib = std::env::join_paths(dirs).unwrap();
    let shadow = case.0.join("bcrypt.lib");
    // Copy only this small import library. Never modify shared SDK inputs.
    fs::copy(files["lib.bcrypt.lib"]["path"].as_str().unwrap(), &shadow).unwrap();
    let selected = run(case.plan().env("LIB", &lib), 0);
    assert_eq!(
        selected["tools"]["base"]["files"]["lib.bcrypt.lib"]["search_index"],
        0
    );
    let mtime = shadow.metadata().unwrap().modified().unwrap();
    let mut data = fs::read(&shadow).unwrap();
    *data.last_mut().unwrap() ^= 1;
    fs::write(&shadow, data).unwrap();
    fs::File::options()
        .write(true)
        .open(&shadow)
        .unwrap()
        .set_modified(mtime)
        .unwrap();
    let failure = run(case.plan().env("LIB", &lib), 2);
    assert!(reason(&failure).contains("lib.bcrypt.lib"), "{failure}");
    fs::write(&shadow, b"broken archive").unwrap();
    let invalid = run(case.tool("show").env("LIB", &lib), 2);
    assert!(reason(&invalid).contains("lib.bcrypt.lib"), "{invalid}");
    assert!(!case.0.join(".lite").exists());
}

#[test]
fn locked_delegation_rejects_an_unverified_executable_before_version_probe() {
    let case = Case::new("delegate");
    let text = include_str!("v06/lock/required.txt")
        .lines()
        .filter(|s| s.contains('='))
        .map(|s| format!("{s}\n"))
        .collect::<String>();
    fs::write(
        case.0.join(LOCK),
        format!("{text}native={}\n", "0".repeat(64)),
    )
    .unwrap();
    let bad = run(
        case.cmd(&["build", "main.lite", "--backend", "selfhost", "--locked"])
            .env("LITE_NATIVE", SEED),
        2,
    );
    assert!(
        reason(&bad).contains(LOCK) && reason(&bad).contains("native"),
        "{bad}"
    );
}
