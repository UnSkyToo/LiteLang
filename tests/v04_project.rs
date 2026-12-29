//! v0.4 A03, A07, A10, A11. Independently authored projects and byte offsets.
//! cargo test --locked --test v04_project -- --include-ignored (Windows x64)

#[path = "v04_project/modules.rs"]
mod modules;
#[cfg(all(windows, target_arch = "x86_64"))]
#[path = "v04_project/native.rs"]
mod native;
#[path = "v04_project/platform.rs"]
mod platform;
#[path = "v04_project/scope.rs"]
mod scope;

use serde_json::{Value, json};
use std::fs;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

const ROOT: &str = "工程 甲🦀";
const MAIN: &str = "src/cmd/app/main.lite";
const SINGLE: &str = "[project]\nname = \"demo\"\nsource = \"src\"\n[targets]\napp = \"cmd.app\"\n";
const MULTI: &str = "\u{feff}# 清单\r\n[targets]\r\nother = \"cmd.other\"\r\napp\t=\t\"cmd.app\" # 入口\r\n\r\n[project]\r\nsource=\"src\"\r\nname=\"demo_2\"\r\n";
const ANSWER: &str = "int Main() { return 42; }";

struct Case {
    cwd: PathBuf,
    dir: PathBuf,
}

impl Case {
    fn new(main: &str) -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let exe = std::env::current_exe().unwrap();
        let cwd = loop {
            let id = NEXT.fetch_add(1, Ordering::Relaxed);
            let path = exe
                .parent()
                .unwrap()
                .join(format!("kp-{}-{id}", std::process::id()));
            match fs::create_dir(&path) {
                Ok(()) => break path,
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => panic!("{path:?}: {e}"),
            }
        };
        let dir = cwd.join(ROOT);
        let case = Self { cwd, dir };
        case.write("lite.toml", SINGLE);
        case.write(MAIN, main);
        case
    }

    fn write(&self, name: &str, bytes: impl AsRef<[u8]>) {
        let path = self.dir.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, bytes).unwrap();
    }

    #[track_caller]
    fn run(&self, cmd: &mut Command, code: i32) -> (Vec<u8>, String) {
        let stdout = self.cwd.join("out");
        let stderr = self.cwd.join("err");
        let mut child = cmd
            .current_dir(&self.cwd)
            .stdin(Stdio::null())
            .stdout(fs::File::create(&stdout).unwrap())
            .stderr(fs::File::create(&stderr).unwrap())
            .spawn()
            .unwrap_or_else(|e| panic!("{cmd:?}: {e}"));
        let start = Instant::now();
        let status = loop {
            if let Some(status) = child.try_wait().unwrap() {
                break status;
            }
            if start.elapsed() > Duration::from_secs(90) {
                let _ = child.kill();
                let _ = child.wait();
                panic!("timeout {cmd:?}");
            }
            std::thread::sleep(Duration::from_millis(5));
        };
        let out = fs::read(stdout).unwrap();
        let err = String::from_utf8_lossy(&fs::read(stderr).unwrap()).into_owned();
        assert_eq!(
            status.code(),
            Some(code),
            "{cmd:?}\n{}\n{err}",
            String::from_utf8_lossy(&out)
        );
        (out, err)
    }

    #[track_caller]
    fn cli(&self, verb: &str, args: &[&str], code: i32) -> Value {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_lite"));
        cmd.arg(verb).args(args).arg("--json");
        if verb != "build" || code != 0 {
            cmd.env("LITE_LLC", self.cwd.join("missing-llc.exe"))
                .env("LITE_PYTHON", self.cwd.join("missing-python.exe"));
        }
        let (stdout, stderr) = self.run(&mut cmd, code);
        let v: Value = serde_json::from_slice(&stdout).unwrap_or_else(|e| {
            panic!(
                "{cmd:?}: {e}\n{}\n{stderr}",
                String::from_utf8_lossy(&stdout)
            )
        });
        let version = if verb == "build" && args.contains(&"--all-targets") {
            2
        } else {
            1
        };
        assert_eq!(v["version"], version, "{v}");
        if matches!(verb, "check" | "api" | "build" | "fix") {
            assert_eq!(v["ok"], code == 0, "{v}");
            assert_eq!(array(&v["diagnostics"]).is_empty(), code == 0, "{v}");
        }
        v
    }

    #[track_caller]
    fn project(&self, verb: &str, args: &[&str], code: i32) -> Value {
        let manifest = format!("{ROOT}/lite.toml");
        let mut options = vec!["--project", &manifest];
        options.extend_from_slice(args);
        self.cli(verb, &options, code)
    }

    #[track_caller]
    fn check(&self) {
        let v = self.project("check", &["--no-gc"], 0);
        assert_eq!(v["requires_gc"], false);
    }

    #[track_caller]
    fn definition(&self, file: &str, offset: usize, expected: Value) {
        let v = self.project(
            "definition",
            &[
                "--target",
                "app",
                "--file",
                file,
                "--offset",
                &offset.to_string(),
            ],
            0,
        );
        assert_eq!(v["resolution"], "resolved", "{v}");
        assert_eq!(v["coverage"]["complete"], true, "{v}");
        assert_eq!(v["symbol"]["definition"], expected, "{v}");
    }
}

impl Drop for Case {
    fn drop(&mut self) {
        if std::thread::panicking() {
            eprintln!("kept failing project in {}", self.cwd.display());
        } else {
            fs::remove_dir_all(&self.cwd).unwrap();
        }
    }
}

#[track_caller]
fn array(items: &Value) -> &[Value] {
    items
        .as_array()
        .unwrap_or_else(|| panic!("expected array, got {items}"))
}

#[track_caller]
fn named<'a>(items: &'a Value, name: &str) -> &'a Value {
    let mut matches = array(items).iter().filter(|item| item["name"] == name);
    let hit = matches
        .next()
        .unwrap_or_else(|| panic!("missing {name} in {items}"));
    assert!(matches.next().is_none(), "duplicate {name} in {items}");
    hit
}

fn span(file: &str, start: usize, len: usize) -> Value {
    json!({"file":file,"start":start,"end":start+len})
}

fn site(file: &str, source: &str, token: &str) -> Value {
    span(file, source.find(token).unwrap(), token.len())
}

#[track_caller]
fn diagnostic<'a>(v: &'a Value, codes: &[&str], expected: Value) -> &'a Value {
    array(&v["diagnostics"])
        .iter()
        .find(|d| codes.contains(&d["code"].as_str().unwrap()) && d["primary"] == expected)
        .unwrap_or_else(|| panic!("missing {codes:?} at {expected} in {v}"))
}

#[track_caller]
fn related(d: &Value, expected: Value) {
    assert!(
        array(&d["related"])
            .iter()
            .any(|s| s["file"] == expected["file"]
                && s["start"] == expected["start"]
                && s["end"] == expected["end"]),
        "missing related {expected} in {d}"
    );
}
