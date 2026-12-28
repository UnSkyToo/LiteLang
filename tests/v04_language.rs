//! v0.4 A04–A06, A08–A09 and A11. Native cases require Windows x64,
//! LLVM and MSVC: cargo test --locked --test v04_language -- --ignored.

#[path = "v04_language/abilities.rs"]
mod abilities;
#[path = "v04_language/collections.rs"]
mod collections;
#[path = "v04_language/effects.rs"]
mod effects;
#[cfg(all(windows, target_arch = "x86_64"))]
#[path = "v04_language/native.rs"]
mod native;

use serde_json::{Value, json};
use std::fs;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

struct Case(PathBuf);

impl Case {
    fn new(source: &str) -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let exe = std::env::current_exe().unwrap();
        let case = loop {
            let n = NEXT.fetch_add(1, Ordering::Relaxed);
            let dir = exe
                .parent()
                .unwrap()
                .join(format!("v04-lang-{}-{n}", std::process::id()));
            match fs::create_dir(&dir) {
                Ok(()) => break Self(dir),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => panic!("{dir:?}: {e}"),
            }
        };
        case.write("main.lite", source);
        case
    }

    fn write(&self, file: &str, src: &str) {
        fs::write(self.0.join(file), src).unwrap();
    }

    // Bound growing generic instances and generated loops. Use files to avoid
    // deadlock on long diagnostics, and keep both streams on failure.
    #[track_caller]
    fn run(&self, cmd: &mut Command, status: i32) -> (Vec<u8>, String) {
        let out = self.0.join("stdout");
        let err = self.0.join("stderr");
        let mut child = cmd
            .current_dir(&self.0)
            .stdin(Stdio::null())
            .stdout(fs::File::create(&out).unwrap())
            .stderr(fs::File::create(&err).unwrap())
            .spawn()
            .unwrap_or_else(|e| panic!("{cmd:?}: {e}"));
        let start = Instant::now();
        let result = loop {
            if let Some(result) = child.try_wait().unwrap() {
                break result;
            }
            if start.elapsed() > Duration::from_secs(90) {
                let _ = child.kill();
                let _ = child.wait();
                panic!("timeout: {cmd:?}");
            }
            std::thread::sleep(Duration::from_millis(5));
        };
        let stdout = fs::read(out).unwrap();
        let stderr = String::from_utf8_lossy(&fs::read(err).unwrap()).into_owned();
        assert_eq!(
            result.code(),
            Some(status),
            "{cmd:?}\n{}\n{stderr}",
            String::from_utf8_lossy(&stdout)
        );
        (stdout, stderr)
    }

    #[track_caller]
    fn report(&self, args: &[&str], status: i32) -> Value {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_lite"));
        cmd.args(args).arg("--json");
        let frontend = args[0] != "build" || status != 0;
        if frontend {
            cmd.env("LITE_LLC", self.0.join("missing-llc.exe"))
                .env("LITE_PYTHON", self.0.join("missing-python.exe"));
        }
        let (out, err) = self.run(&mut cmd, status);
        let report: Value = serde_json::from_slice(&out)
            .unwrap_or_else(|e| panic!("{e}\n{}\n{err}", String::from_utf8_lossy(&out)));
        assert_eq!(report["version"], 1);
        assert_eq!(report["ok"], status == 0, "{report}");
        assert_eq!(
            report["diagnostics"].as_array().unwrap().is_empty(),
            status == 0,
            "{report}"
        );
        if frontend {
            assert!(!self.0.join(".lite").exists() && !self.0.join("main.exe").exists());
        }
        report
    }

    #[track_caller]
    fn check(&self) {
        let report = self.report(&["check", "main.lite", "--no-gc"], 0);
        assert_eq!(report["requires_gc"], false);
    }

    #[track_caller]
    fn error(&self, codes: &[&str], site: &str) -> Value {
        let source = fs::read_to_string(self.0.join("main.lite")).unwrap();
        let report = self.report(&["check", "main.lite"], 1);
        report["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .find(|d| {
                d["severity"] == "error"
                    && codes.contains(&d["code"].as_str().unwrap())
                    && at(&d["primary"], &source, site)
            })
            .unwrap_or_else(|| panic!("expected {codes:?} at {site}\n{source}\n{report}"))
            .clone()
    }
}

impl Drop for Case {
    fn drop(&mut self) {
        if std::thread::panicking() {
            eprintln!("kept failing case in {}", self.0.display());
        } else {
            fs::remove_dir_all(&self.0).unwrap();
        }
    }
}

// A diagnostic may select the offending token or expression. Reject a span
// covering the whole statement/function, or the same text at a different site.
fn at(span: &Value, source: &str, site: &str) -> bool {
    let offset = source
        .rfind(site)
        .unwrap_or_else(|| panic!("missing {site} in {source}"));
    let start = span["start"].as_u64().unwrap() as usize;
    let end = span["end"].as_u64().unwrap() as usize;
    span["file"] == "main.lite"
        && offset <= start
        && start < end
        && end <= offset + site.len()
        && source.get(start..end).is_some()
}

#[track_caller]
fn related(d: &Value, source: &str, site: &str) {
    assert!(
        d["related"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| at(r, source, site)),
        "expected related site {site} in {d}"
    );
}

#[track_caller]
fn reject(source: &str, codes: &[&str], site: &str) -> Value {
    Case::new(source).error(codes, site)
}

fn named<'a>(items: &'a Value, name: &str) -> &'a Value {
    items
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["name"] == name)
        .unwrap_or_else(|| panic!("missing {name} in {items}"))
}
