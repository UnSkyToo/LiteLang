//! v0.4 A15–A19. Each request starts a fresh process. No compiler APIs or
//! generated answers are used for source positions, expected edits or output.

#[path = "v04_queries/context.rs"]
mod context;
#[path = "v04_queries/impact.rs"]
mod impact;
#[cfg(all(windows, target_arch = "x86_64"))]
#[path = "v04_queries/native.rs"]
mod native;
#[path = "v04_queries/navigation.rs"]
mod navigation;
#[path = "v04_queries/protection.rs"]
mod protection;
#[path = "v04_queries/rename.rs"]
mod rename;

use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::SystemTime;

const LITE: &str = env!("CARGO_BIN_EXE_lite");
const MAIN: &str = "main.lite";
const MANIFEST: &str = "[project]\nname = \"sample\"\nsource = \"src\"\n\
    [targets]\nalpha = \"cmd.alpha\"\nbeta = \"cmd.beta\"\n";
const A: &str = "src/cmd/alpha/main.lite";
const B: &str = "src/cmd/beta/main.lite";
const BRIDGE: &str = "src/bridge/run.lite";
const FIRST: &str = "src/first/ops.lite";
const OTHER: &str = "src/other/ops.lite";
const ALPHA: &str = "\u{feff}import first as math;\r\nimport bridge;\r\n\
    int Main() {\r\n    // 中文 math.Next(0)\r\n    let n = math.Next(10);\r\n    \
    print($\"math.Next {math.Next(n)}\");\r\n    return bridge.Run();\r\n}\r\n";
const BETA: &str = "import other as math;\nimport bridge;\n\
    int Main() { print(\"math.Next\"); return math.Next(bridge.Run()); }\n";
const RUN: &str = "import first;\npub int Run() { return first.Next(41); }\n";
const OPS: &str = "pub int Next(int x) { return x + 1; }\npub int Offset() { return 0; }\n";
const SECOND: &str = "pub int Next(int x) { return x + 2; }\n";

struct Case(PathBuf);

impl Case {
    fn new(file: &str, source: &str) -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let root = Path::new(LITE).parent().unwrap();
        let dir = loop {
            let id = NEXT.fetch_add(1, Ordering::Relaxed);
            let path = root.join(format!("查询 项目-{}-{id}", std::process::id()));
            match fs::create_dir(&path) {
                Ok(()) => break path,
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => panic!("{}: {e}", path.display()),
            }
        };
        let case = Self(dir);
        case.write(file, source);
        case
    }

    fn project() -> Self {
        let case = Self::new("lite.toml", MANIFEST);
        // Deliberately create files in the opposite order from the target list.
        for (path, text) in [
            (B, BETA),
            (OTHER, SECOND),
            (BRIDGE, RUN),
            (A, ALPHA),
            (FIRST, OPS),
        ] {
            case.write(path, text);
        }
        case
    }

    fn write(&self, path: &str, text: &str) {
        let path = self.0.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, text).unwrap();
        // A "no-op" write would otherwise be invisible in the byte comparison.
        fs::File::options()
            .write(true)
            .open(path)
            .unwrap()
            .set_modified(SystemTime::UNIX_EPOCH)
            .unwrap();
    }

    fn expect(&self, path: &str, text: &str) {
        assert_eq!(
            fs::read_to_string(self.0.join(path)).unwrap(),
            text,
            "{path}"
        );
    }

    fn offline(&self, args: &[&str], statuses: &[i32]) -> Output {
        let before = tree(&self.0);
        let out = Command::new(LITE)
            .current_dir(&self.0)
            .args(args)
            .env("LITE_LLC", self.0.join("missing-llc.exe"))
            .env("LITE_PYTHON", self.0.join("missing-python.exe"))
            .output()
            .unwrap();
        if !args.contains(&"--apply") || !statuses.contains(&0) {
            assert_eq!(tree(&self.0), before, "unexpected write by {args:?}");
        }
        assert!(
            out.status
                .code()
                .is_some_and(|code| statuses.contains(&code)),
            "{args:?} expected {statuses:?}\n{out:?}"
        );
        out
    }

    fn report(&self, args: &[&str], status: i32) -> Value {
        let out = self.offline(&[args, &["--json"]].concat(), &[status]);
        let value: Value = serde_json::from_slice(&out.stdout)
            .unwrap_or_else(|e| panic!("{args:?}: {e}\n{out:?}"));
        assert_eq!(value["version"], 1, "{value}");
        if !matches!(args[0], "fix" | "check" | "api") {
            assert_eq!(value["query"], args[0], "{value}");
        }
        value
    }

    fn all(&self, verb: &str, args: &[&str], status: i32) -> Value {
        self.report(
            &[&[verb, "--project", "lite.toml", "--all-targets"], args].concat(),
            status,
        )
    }
}

impl Drop for Case {
    fn drop(&mut self) {
        if std::thread::panicking() {
            eprintln!("kept failing inputs in {}", self.0.display());
        } else {
            fs::remove_dir_all(&self.0).unwrap();
        }
    }
}

fn tree(dir: &Path) -> BTreeMap<PathBuf, (Vec<u8>, SystemTime)> {
    let mut files = BTreeMap::new();
    for entry in fs::read_dir(dir).unwrap() {
        let entry = entry.unwrap();
        let path = entry.path();
        let kind = entry.file_type().unwrap();
        if kind.is_dir() {
            files.extend(tree(&path));
        } else if kind.is_file() {
            files.insert(
                path.clone(),
                (
                    fs::read(path).unwrap(),
                    entry.metadata().unwrap().modified().unwrap(),
                ),
            );
        }
    }
    files
}

fn array(v: &Value) -> &[Value] {
    v.as_array()
        .unwrap_or_else(|| panic!("expected array, got {v}"))
}

fn token(v: &Value) -> &str {
    v.as_str()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| panic!("expected nonempty string, got {v}"))
}

fn fingerprint<'a>(report: &'a Value, file: &str) -> &'a str {
    let input = array(&report["inputs"])
        .iter()
        .find(|v| v["file"] == file)
        .unwrap_or_else(|| panic!("missing {file} in {}", report["inputs"]));
    token(&input["fingerprint"])
}

fn location(v: &Value, file: &str, start: usize, len: usize) {
    assert_eq!(v["file"], file, "{v}");
    assert_eq!(v["start"], start, "{v}");
    assert_eq!(v["end"], start + len, "{v}");
}

fn coverage(v: &Value, scope: &str, targets: &[&str], complete: bool) {
    let c = &v["coverage"];
    assert_eq!(c["scope"], scope, "{v}");
    assert_eq!(c["targets"], json!(targets), "{c}");
    assert_eq!(c["complete"], complete, "{c}");
    assert_eq!(array(&c["blocked"]).is_empty(), complete, "{c}");
}

// Query-specific evidence may be nested in a path, a contract, or a hit.
// Match complete values and complete spans, never substrings of encoded JSON.
fn any(v: &Value, predicate: impl Fn(&Value) -> bool + Copy) -> bool {
    predicate(v)
        || match v {
            Value::Object(map) => map.values().any(|child| any(child, predicate)),
            Value::Array(items) => items.iter().any(|child| any(child, predicate)),
            _ => false,
        }
}

fn contains(v: &Value, needle: &str) -> bool {
    any(v, |item| item == needle)
}

fn has_location(v: &Value, file: &str, start: usize, len: usize) -> bool {
    any(v, |item| {
        item["file"] == file && item["start"] == start && item["end"] == start + len
    })
}
