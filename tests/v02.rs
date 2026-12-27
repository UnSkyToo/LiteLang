//! Process-level acceptance for A02–A07 and A10. Native cases require Windows x64,
//! LLVM and MSVC. Run them with cargo test --locked --test v02 -- --ignored.

#[allow(dead_code)]
mod common;
#[path = "v02/flow.rs"]
mod flow;
#[path = "v02/modules.rs"]
mod modules;
#[cfg(all(windows, target_arch = "x86_64"))]
#[path = "v02/native.rs"]
mod native;
#[path = "v02/text.rs"]
mod text;

use common::{Case, run};
use serde_json::{Value, json};
use std::{fs, process::Command};

impl Case {
    fn module(&self, file: &str, source: &str) {
        fs::write(self.dir.join(file), source).unwrap();
    }

    fn frontend(&self, verb: &str, file: &str, strict: bool, expected: i32) -> Value {
        let mut command = Command::new(env!("CARGO_BIN_EXE_lite"));
        command
            .current_dir(&self.dir)
            .args([verb, file])
            .env("LITE_LLC", self.dir.join("missing-llc.exe"))
            .env("LITE_PYTHON", self.dir.join("missing-python.exe"));
        if strict {
            command.arg("--no-gc");
        }
        let result = report(&mut command, expected);
        assert!(!self.dir.join(".lite").exists());
        assert!(!self.dir.join(format!("{}.exe", self.name)).exists());
        result
    }

    fn check(&self, strict: bool, expected: i32) -> Value {
        self.frontend("check", &format!("{}.lite", self.name), strict, expected)
    }

    fn error(&self, code: &str) -> Value {
        let result = self.check(false, 1);
        diagnostic(&result, code).clone()
    }
}

fn report(command: &mut Command, expected: i32) -> Value {
    let out = run(command.arg("--json"), expected);
    let result: Value =
        serde_json::from_slice(&out.stdout).unwrap_or_else(|e| panic!("{command:?}: {e}\n{out:?}"));
    assert_eq!(result["version"], 1);
    assert_eq!(result["ok"], expected == 0);
    let errors = result["diagnostics"].as_array().unwrap();
    assert_eq!(errors.is_empty(), expected == 0, "{result}");
    for d in errors {
        assert_eq!(d["severity"], "error");
        assert!(d["message"].as_str().is_some_and(|s| !s.is_empty()));
        assert!(d["related"].is_array() && d["suggestions"].is_array());
        assert!(d["primary"]["file"].is_string(), "{d}");
        assert!(d["primary"]["start"].as_u64().unwrap() <= d["primary"]["end"].as_u64().unwrap());
    }
    result
}

fn diagnostic<'a>(result: &'a Value, code: &str) -> &'a Value {
    result["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["code"] == code)
        .unwrap_or_else(|| panic!("missing {code} in {result}"))
}

// For errors without an assigned number, still reject accidental syntax failures.
fn semantic_error(source: &str) {
    let result = Case::new("main", source).check(false, 1);
    let code = result["diagnostics"][0]["code"].as_str().unwrap();
    assert!(
        code.starts_with('E') && !code.starts_with("E00"),
        "{source}\n{result}"
    );
}

fn span<'a>(source: &'a str, file: &str, site: &Value) -> &'a str {
    assert_eq!(site["file"], file, "{site}");
    let start = site["start"].as_u64().unwrap() as usize;
    let end = site["end"].as_u64().unwrap() as usize;
    &source[start..end]
}

fn related(d: &Value, file: &str, source: &str, needle: &str) {
    assert!(
        d["related"]
            .as_array()
            .unwrap()
            .iter()
            .any(|site| site["file"] == file && span(source, file, site).contains(needle)),
        "missing {file} reference to {needle} in {d}"
    );
}

fn named<'a>(items: &'a Value, name: &str) -> &'a Value {
    items
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["name"] == name)
        .unwrap_or_else(|| panic!("missing {name} in {items}"))
}
