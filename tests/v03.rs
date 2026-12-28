//! v0.3 A04–A12. Run the native half on Windows x64 with
//! cargo test --locked --test v03 -- --ignored.

#[path = "v03/collections.rs"]
mod collections;
#[path = "v03/language.rs"]
mod language;
#[path = "v03/link.rs"]
mod link;
#[cfg(all(windows, target_arch = "x86_64"))]
#[path = "v03/native.rs"]
mod native;
#[path = "v03/ownership.rs"]
mod ownership;

use serde_json::{Value, json};
use std::fs;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

const AST: &str = include_str!("v03/ast.lite");
const MAIN: &str = include_str!("v03/main.lite");

struct Case(PathBuf);

impl Case {
    fn new(source: &str) -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        // Follow --target-dir, even when multiple working copies test in parallel.
        let exe = std::env::current_exe().unwrap();
        let dir = loop {
            let n = NEXT.fetch_add(1, Ordering::Relaxed);
            let dir = exe
                .parent()
                .unwrap()
                .join(format!("v03-{}-{n}", std::process::id()));
            match fs::create_dir(&dir) {
                Ok(()) => break dir,
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => panic!("{dir:?}: {e}"),
            }
        };
        let case = Self(dir);
        case.write("main.lite", source);
        case
    }

    fn write(&self, file: &str, source: &str) {
        fs::write(self.0.join(file), source).unwrap();
    }

    fn ast(source: &str) -> Self {
        let case = Self::new(source);
        case.write("ast.lite", AST);
        case
    }

    // Files avoid blocking on full pipes for long diagnostics. Bound both
    // specialization of recursive generics and execution of generated loops.
    fn run(&self, cmd: &mut Command, status: i32) -> (Vec<u8>, String) {
        let out = self.0.join("stdout");
        let err = self.0.join("stderr");
        let mut child = cmd
            .current_dir(&self.0)
            .stdout(fs::File::create(&out).unwrap())
            .stderr(fs::File::create(&err).unwrap())
            .spawn()
            .unwrap_or_else(|e| panic!("{cmd:?}: {e}"));
        let start = Instant::now();
        let result = loop {
            if let Some(result) = child.try_wait().unwrap() {
                break result;
            }
            if start.elapsed() > Duration::from_secs(60) {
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

    fn report(&self, args: &[&str], status: i32) -> Value {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_lite"));
        cmd.args(args).arg("--json").stdin(Stdio::null());
        let frontend = args[0] != "build" || status != 0;
        if frontend {
            cmd.env("LITE_LLC", self.0.join("missing-llc.exe"))
                .env("LITE_PYTHON", self.0.join("missing-python.exe"));
        }
        let (stdout, stderr) = self.run(&mut cmd, status);
        let result: Value = serde_json::from_slice(&stdout)
            .unwrap_or_else(|e| panic!("{e}\n{}\n{stderr}", String::from_utf8_lossy(&stdout)));
        assert_eq!(result["version"], 1);
        assert_eq!(result["ok"], status == 0, "{result}");
        assert_eq!(
            result["diagnostics"].as_array().unwrap().is_empty(),
            status == 0,
            "{result}"
        );
        if frontend {
            assert!(!self.0.join(".lite").exists() && !self.0.join("main.exe").exists());
        }
        result
    }

    fn check(&self) {
        let report = self.report(&["check", "main.lite", "--no-gc"], 0);
        assert_eq!(report["requires_gc"], false);
    }

    #[track_caller]
    fn error(&self, file: &str, codes: &[&str], site: &str) -> Value {
        let report = self.report(&["check", "main.lite"], 1);
        let source = fs::read_to_string(self.0.join(file)).unwrap();
        report["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .find(|d| {
                codes.contains(&d["code"].as_str().unwrap())
                    && d["severity"] == "error"
                    && overlaps(&d["primary"], file, &source, site)
            })
            .unwrap_or_else(|| panic!("expected {codes:?} at {site} in {file}\n{source}\n{report}"))
            .clone()
    }
}

impl Drop for Case {
    fn drop(&mut self) {
        if std::thread::panicking() {
            eprintln!("kept source and output in {}", self.0.display());
        } else {
            fs::remove_dir_all(&self.0).unwrap();
        }
    }
}

fn overlaps(span: &Value, file: &str, source: &str, site: &str) -> bool {
    if span["file"] != file {
        return false;
    }
    let at = source
        .rfind(site)
        .unwrap_or_else(|| panic!("{site} missing in {source}"));
    let start = span["start"].as_u64().unwrap() as usize;
    let end = span["end"].as_u64().unwrap() as usize;
    assert!(source.get(start..end).is_some(), "{span}");
    start < end && start < at + site.len() && end > at
}

#[track_caller]
fn related(d: &Value, file: &str, source: &str, site: &str) {
    assert!(
        d["related"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| overlaps(r, file, source, site)),
        "missing reference to {site} in {d}"
    );
}

#[track_caller]
fn reject(source: &str, code: &str, site: &str) -> Value {
    Case::new(source).error("main.lite", &[code], site)
}

fn named<'a>(items: &'a Value, name: &str) -> &'a Value {
    items
        .as_array()
        .unwrap()
        .iter()
        .find(|v| v["name"] == name)
        .unwrap_or_else(|| panic!("{name} missing in {items}"))
}
