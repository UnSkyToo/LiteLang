//! v0.3.0 A16–A18, through the public CLI only.
//! Native behavior checks: cargo test --locked --test fixes -- --ignored

#[path = "fixes/diagnostics.rs"]
mod diagnostics;
#[path = "fixes/edits.rs"]
mod edits;
#[path = "fixes/migration.rs"]
mod migration;
#[cfg(all(windows, target_arch = "x86_64"))]
#[path = "fixes/native.rs"]
mod native;

use serde_json::{Value, json};
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::SystemTime;

const LITE: &str = env!("CARGO_BIN_EXE_lite");
const MAIN: &str = "main.lite";
const HELPER: &str = "helper.lite";

struct Case(PathBuf);

impl Case {
    fn new(source: &str) -> Self {
        // Keep both the project and its "outside" sibling under this Cargo profile.
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let parent = Path::new(LITE).parent().unwrap();
        let root = loop {
            let id = NEXT.fetch_add(1, Ordering::Relaxed);
            let path = parent.join(format!("fix-{}-{id}", std::process::id()));
            match fs::create_dir(&path) {
                Ok(()) => break path,
                Err(e) if e.kind() == ErrorKind::AlreadyExists => continue,
                Err(e) => panic!("{}: {e}", path.display()),
            }
        };
        let case = Self(root);
        fs::create_dir(case.dir()).unwrap();
        case.write(MAIN, source);
        case
    }

    fn dir(&self) -> PathBuf {
        self.0.join("修复 项目")
    }

    fn write(&self, name: &str, source: &str) {
        fs::write(self.dir().join(name), source).unwrap();
    }

    fn expect(&self, name: &str, source: &str) {
        assert_eq!(
            fs::read(self.dir().join(name)).unwrap(),
            source.as_bytes(),
            "{name}"
        );
    }

    // Make a same-content rewrite observable even on coarse filesystem clocks.
    fn mark(&self, name: &str) -> SystemTime {
        let file = fs::File::options()
            .write(true)
            .open(self.dir().join(name))
            .unwrap();
        file.set_modified(SystemTime::UNIX_EPOCH).unwrap();
        file.metadata().unwrap().modified().unwrap()
    }

    fn unchanged(&self, name: &str, source: &str, stamp: SystemTime) {
        self.expect(name, source);
        assert_eq!(
            fs::metadata(self.dir().join(name))
                .unwrap()
                .modified()
                .unwrap(),
            stamp,
            "{name}"
        );
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(LITE);
        command
            .current_dir(self.dir())
            .args(args)
            .env("LITE_LLC", self.dir().join("missing-llc.exe"))
            .env("LITE_PYTHON", self.dir().join("missing-python.exe"));
        command
    }

    fn frontend(&self, args: &[&str], status: i32) -> Output {
        let output = run(&mut self.command(args), status);
        assert!(!self.dir().join("main.exe").exists());
        assert!(!self.dir().join(".lite").exists());
        output
    }

    fn report(&self, args: &[&str], status: i32) -> Value {
        let mut args = args.to_vec();
        args.push("--json");
        let out = self.frontend(&args, status);
        let value: Value = serde_json::from_slice(&out.stdout)
            .unwrap_or_else(|e| panic!("{args:?}: {e}\n{out:?}"));
        assert_eq!(value["version"], 1, "{value}");
        assert_eq!(value["ok"], status == 0, "{value}");
        assert_eq!(errors(&value).is_empty(), status == 0, "{value}");
        for d in errors(&value) {
            assert_eq!(d["severity"], "error", "{d}");
            assert!(d["message"].as_str().is_some_and(|s| !s.is_empty()), "{d}");
            assert!(
                d["related"].is_array() && d["suggestions"].is_array(),
                "{d}"
            );
        }
        value
    }

    fn check_build(&self, codes: &[&str]) -> Value {
        let check = self.report(&["check", MAIN, "--no-gc"], 1);
        let build = self.report(&["build", MAIN, "--no-gc"], 1);
        assert_eq!(check["diagnostics"], build["diagnostics"]);
        let actual: Vec<_> = errors(&check)
            .iter()
            .map(|d| d["code"].as_str().unwrap())
            .collect();
        assert_eq!(actual, codes, "{check}");
        check
    }

    fn preview(&self, status: i32) -> Value {
        let value = self.report(&["fix", MAIN, "--no-gc"], status);
        assert_eq!(value["mode"], "preview", "{value}");
        assert_eq!(value["applied"], false, "{value}");
        value
    }

    fn apply(&self, status: i32) -> Value {
        let value = self.report(&["fix", MAIN, "--apply", "--no-gc"], status);
        assert_eq!(value["mode"], "apply", "{value}");
        assert!(value["applied"].is_boolean(), "{value}");
        value
    }

    fn no_automatic_fix(&self, source: &str, code: &str) -> Value {
        let stamp = self.mark(MAIN);
        let preview = self.preview(1);
        assert_eq!(preview["groups"], json!([]), "{preview}");
        assert!(
            preview["skipped"].as_array().is_some_and(|s| !s.is_empty()),
            "{preview}"
        );
        let root = errors(&preview)
            .iter()
            .find(|d| d["code"] == code)
            .unwrap_or_else(|| panic!("missing {code}: {source}\n{preview}"));
        let level = match code {
            "E0201" | "E0203" | "E0205" | "E0604" => Some("suggested"),
            "E0701" | "E0801" | "E1101" | "E1202" => Some("requires_context"),
            _ => None,
        };
        if let Some(level) = level {
            assert!(
                root["fixes"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|f| f["applicability"] == level),
                "{root}"
            );
        }
        for d in errors(&preview) {
            for fix in d["fixes"].as_array().unwrap() {
                assert!(
                    fix["effects"].as_array().is_some_and(|a| !a.is_empty()),
                    "{fix}"
                );
                assert!(
                    matches!(
                        fix["applicability"].as_str(),
                        Some("suggested" | "requires_context")
                    ),
                    "{source}\n{d}"
                );
            }
        }
        self.unchanged(MAIN, source, stamp);
        let applied = self.apply(1);
        assert_eq!(applied["applied"], preview["applied"]);
        assert_eq!(applied["diagnostics"], preview["diagnostics"]);
        self.unchanged(MAIN, source, stamp);
        preview
    }
}

impl Drop for Case {
    fn drop(&mut self) {
        if std::thread::panicking() {
            eprintln!("kept failing case in {}", self.dir().display());
        } else {
            fs::remove_dir_all(&self.0).unwrap();
        }
    }
}

fn run(command: &mut Command, status: i32) -> Output {
    let out = command
        .output()
        .unwrap_or_else(|e| panic!("{command:?}: {e}"));
    assert_eq!(out.status.code(), Some(status), "{command:?}\n{out:?}");
    out
}

fn errors(report: &Value) -> &[Value] {
    report["diagnostics"]
        .as_array()
        .unwrap_or_else(|| panic!("{report}"))
}

fn span(file: &str, start: usize, end: usize) -> Value {
    json!({"file":file, "start":start, "end":end})
}

fn insertion(file: &str, at: usize, text: &str) -> Value {
    let mut edit = span(file, at, at);
    edit["replacement"] = json!(text);
    edit
}

fn automatic(d: &Value) -> &Value {
    let mut fixes = d["fixes"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|f| f["applicability"] == "automatic");
    let fix = fixes
        .next()
        .unwrap_or_else(|| panic!("missing automatic fix: {d}"));
    assert!(fixes.next().is_none(), "{d}");
    assert!(
        fix["title"].as_str().is_some_and(|s| !s.is_empty()),
        "{fix}"
    );
    fix
}
