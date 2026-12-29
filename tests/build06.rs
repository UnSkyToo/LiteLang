//! A23–A26. The ordinary cases require no installed toolchain. Run the
//! ignored cases with the configured Windows x64 kit and MSVC.
#![cfg(all(windows, target_arch = "x86_64"))]
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
    time::{SystemTime, UNIX_EPOCH},
};

#[path = "v06/build/native.rs"]
mod native;

struct Project(PathBuf);

impl Project {
    fn new(label: &str) -> Self {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("target/v06/build/tests");
        fs::create_dir_all(&root).unwrap();
        let path = root.join(format!(
            "{label}-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&path).unwrap();
        let p = Self(path);
        p.put("lite.toml","[project]\nname=\"mini\"\nsource=\"src\"\n[targets]\ntwo=\"two\"\none=\"one\"\n[profile.release]\noptimize=\"size\"\n");
        p.put("src/one/entry.lite", "int Main() { return 41; }\n");
        p.put(
            "src/two/entry.lite",
            "T Pick<T>(T a, T b) { return a; }\nint Main() { return Pick(42, 43); }\n",
        );
        p
    }

    fn put(&self, path: &str, source: &str) {
        let file = self.0.join(path);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, source).unwrap()
    }

    fn cmd(&self, verb: &str) -> Command {
        let mut c = Command::new(env!("CARGO_BIN_EXE_lite"));
        c.current_dir(&self.0).arg(verb).arg("--json");
        c
    }

    fn all(&self) -> Command {
        let mut cmd = self.cmd("build");
        cmd.args([
            "--project",
            "lite.toml",
            "--all-targets",
            "--profile",
            "dev",
        ]);
        cmd
    }

    fn build(&self, extra: &[&str], expected: i32) -> Value {
        parse(self.all().args(extra).output().unwrap(), expected)
    }
}

impl Drop for Project {
    fn drop(&mut self) {
        if std::thread::panicking() {
            eprintln!("保留可重放输入 {}", self.0.display());
        } else {
            fs::remove_dir_all(&self.0).unwrap()
        }
    }
}

fn parse(out: Output, expected: i32) -> Value {
    assert_eq!(out.status.code(), Some(expected), "{out:?}");
    let value: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(value["version"], 2);
    assert_eq!(value["ok"], expected == 0, "{value}");
    value
}

#[test]
fn offline_plan_is_read_only_and_binds_pages_to_dependencies() {
    let p = Project::new("只读 计划");
    let plan = |args: &[&str], code| {
        let output = p
            .all()
            .arg("--plan")
            .env("LITE_OPT", p.0.join("missing-opt.exe"))
            .args(args)
            .output()
            .unwrap();
        if code == 0 && args.contains(&"--max-bytes") {
            assert!(output.stdout.len() <= 1024)
        }
        parse(output, code)
    };
    let v = plan(&["--why"], 0);
    assert_eq!(v["status"], "planned");
    assert_eq!(v["configuration"]["machine"], 0);
    assert_eq!(v["tools"]["base"]["status"], "unknown");
    assert_eq!(v["outputs"][0]["target"], "one");
    assert_eq!(v["outputs"][1]["target"], "two");
    assert_eq!(v["outputs"][1]["phases"][2]["reason"], "awaiting_object");
    let first = plan(&["--max-bytes", "1024"], 0);
    let cursor = first["cursor"].as_str().unwrap();
    let args = ["--max-bytes", "1024", "--cursor", cursor];
    let next = plan(&args, 0);
    assert_eq!(next["start"], first["items"].as_array().unwrap().len());
    let required = plan(&["--max-bytes", "1"], 2)["required_bytes"]
        .as_u64()
        .unwrap();
    let fit = plan(&["--max-bytes", &required.to_string()], 0);
    assert_eq!(fit.to_string().len() as u64 + 1, required);
    plan(&["--max-bytes", &(required - 1).to_string()], 2);
    p.put("src/two/new.lite", "int More() { return 1; }\n");
    plan(&args, 2);
    plan(&["--locked"], 2);
    assert!(!p.0.join(".lite").exists());
    assert!(!p.0.join("lite.toolchain.lock").exists());
}

#[test]
fn conflicts_reject_before_creating_outputs() {
    let p = Project::new("flags");
    for extra in [
        &["--target", "one"][..],
        &["--jobs", "0"],
        &["--jobs", "1", "--jobs", "2"],
        &["--debug", "full"],
        &["--json-version", "1"],
        &["--emit", "mir"],
        &["--profile", "release"],
        &["--optimize", ""],
        &["--linker", "other"],
        &["--platform", "other"],
        &["--cache-bytes", "-1"],
        &["--mir-opt", "on"],
        &["--cursor", "x"],
    ] {
        assert_eq!(p.build(extra, 2)["publication"], "not_published");
    }
    assert!(!p.0.join(".lite").exists());
}

#[test]
fn release_override_single_file_and_missing_import_recovery() {
    let p = Project::new("source");
    let plan = |entry: &[&str], status| {
        parse(
            p.cmd("build")
                .args(["--plan", "--profile", "release"])
                .args(entry)
                .output()
                .unwrap(),
            status,
        )
    };
    let args = ["--project", "lite.toml", "--target", "two"];
    assert_eq!(plan(&args, 0)["configuration"]["module"], "Oz");
    p.put("main.lite", "int Main() { return 0; }\n");
    assert_eq!(plan(&["main.lite"], 0)["configuration"]["module"], "O2");
    assert_eq!(
        plan(&["main.lite", "--optimize", "fast-build"], 0)["configuration"]["machine"],
        0
    );
    p.put(
        "src/two/entry.lite",
        "import lost;\nint Main() { return lost.Value(); }\n",
    );
    let failure = plan(&args, 1);
    assert_eq!(failure["status"], "source_error");
    assert_eq!(
        failure["diagnostics"][0]["primary"]["file"],
        "src/two/entry.lite"
    );
    p.put("src/lost/part.lite", "pub int Value() { return 5; }\n");
    let v = plan(&args, 0);
    assert!(
        v["outputs"][0]["inputs"]
            .get("src/lost/part.lite")
            .is_some()
    );
    assert!(!p.0.join(".lite").exists());
}
