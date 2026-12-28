use super::*;
mod v05;
use crate::fix::transaction::Step;
use lite::workspace::Request;
use serde_json::json;
use std::{
    fs, io,
    path::PathBuf,
    sync::atomic::{AtomicUsize, Ordering},
};

const MANIFEST: &str = "[project]\nname=\"demo\"\nsource=\"src\"\n[targets]\napp=\"app\"\n";
const MAIN: &str = "src/app/main.lite";
const EXTRA: &str = "src/app/辅助 文件.lite";
const DEP: &str = "src/math/main.lite";
const TEXT: &str = "\u{feff}// 🦀\r\nimport math;\r\nint Main() { return math.Sum(); }\r\n";
const HELPER: &str = "int Helper() { return 1; }";
const MATH: &str = "pub int Sum() { return 42; }";
const FILES: [(&str, &str); 4] = [
    ("lite.toml", MANIFEST),
    (MAIN, TEXT),
    (EXTRA, HELPER),
    (DEP, MATH),
];

struct Case(PathBuf);

impl Case {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let parent = std::env::current_exe().unwrap();
        let root = loop {
            let n = NEXT.fetch_add(1, Ordering::Relaxed);
            let path = parent.with_file_name(format!("变更集-{}-{n}", std::process::id()));
            match fs::create_dir(&path) {
                Ok(()) => break path,
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(e) => panic!("{e}"),
            }
        };
        for (file, source) in FILES {
            let path = root.join(file);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, source).unwrap();
        }
        Self(root)
    }
    fn snapshot(&self) -> Snapshot {
        let request = Request {
            project: true,
            all: true,
            entry: self.0.join("lite.toml").to_str().unwrap().into(),
            ..Default::default()
        };
        let s = workspace::snapshot(&request, &Overlay::new()).unwrap();
        assert!(s.diagnostics.is_empty(), "{:?}", s.diagnostics);
        s
    }
    fn run(&self, hook: &mut transaction::Hook) -> Result<(), String> {
        commit_with(&self.snapshot(), &edits(), hook, &mut Value::Null)
    }
    fn check(&self, file: &str, text: &str) {
        assert_eq!(
            fs::read(self.0.join(file)).unwrap(),
            text.as_bytes(),
            "{file}"
        );
    }
    fn unchanged(&self) {
        for (file, text) in FILES {
            self.check(file, text);
        }
        assert_eq!(fs::read_dir(self.0.join("src/app")).unwrap().count(), 2);
    }
}

impl Drop for Case {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

fn edits() -> Overlay {
    Overlay::from([
        (
            MAIN.into(),
            TEXT.replace("math.Sum()", "Helper()").into_bytes(),
        ),
        (EXTRA.into(), HELPER.replace('1', "42").into_bytes()),
    ])
}

#[test]
fn grouped_original_offsets_and_cross_record_conflicts() {
    let dir = Case::new();
    let s = dir.snapshot();
    let record = |edits: Value| json!({"file":MAIN,"original_fingerprint":s.files[s.file(MAIN).unwrap()].fingerprint,"edits":edits});
    let edit = |start: usize, end: usize, to: &str| json!({"start":start,"end":end,"replacement":to,"group":"one"});
    let at = TEXT.find("Sum").unwrap();
    let good = edit(at, at + 3, "Value");
    let insert = edit(TEXT.len(), TEXT.len(), "// 注释");
    let mut patch = json!({"version":1,"base_snapshot":s.fingerprint,"files":[record(json!([insert,good])),record(json!([good]))]});
    let result = apply_to(&s, &patch).unwrap();
    assert_eq!(
        result[MAIN],
        format!("{}// 注释", TEXT.replace("Sum", "Value")).as_bytes()
    );
    for invalid in [
        edit(7, 7, "?"),
        edit(at + 1, at + 2, ""),
        edit(at, at, "bad"),
        edit(5, 4, ""),
        edit(TEXT.len(), TEXT.len(), "x"),
        edit(0, TEXT.len() + 1, ""),
        Value::Null,
    ] {
        patch["files"][1]["edits"][0] = invalid;
        assert!(apply_to(&s, &patch).is_err(), "{patch}");
    }
    patch["files"][1]["edits"][0] = good;
    patch["files"][1]["edits"][0]["group"] = json!("");
    assert!(apply_to(&s, &patch).is_err());
    dir.unchanged();
}

#[test]
fn successful_project_write_and_stale_same_byte_replacement() {
    let dir = Case::new();
    let base = dir.snapshot();
    fs::rename(dir.0.join(DEP), dir.0.join("original")).unwrap();
    fs::write(dir.0.join(DEP), MATH).unwrap();
    assert!(commit_with(&base, &edits(), &mut |_| Ok(()), &mut Value::Null).is_err());
    dir.unchanged();
    dir.run(&mut |_| Ok(())).unwrap();
    for (file, expected) in edits() {
        assert_eq!(fs::read(dir.0.join(file)).unwrap(), expected);
    }
    dir.check(DEP, MATH);
    dir.check("lite.toml", MANIFEST);
}

#[test]
fn new_member_or_manifest_and_dependency_changes_abort_the_batch() {
    for stage in [Step::Snapshot, Step::Replaced(0), Step::FinalCheck] {
        for file in ["src/app/new.lite", "lite.toml", DEP] {
            let dir = Case::new();
            let error = dir
                .run(&mut |at| {
                    if stage == at {
                        fs::write(dir.0.join(file), "// external")?;
                    }
                    Ok(())
                })
                .unwrap_err();
            assert!(error.contains(file), "{error}");
            dir.check(file, "// external");
            dir.check(MAIN, TEXT);
            dir.check(EXTRA, HELPER);
        }
    }
}

#[test]
fn a_disappearing_member_does_not_get_recreated() {
    let dir = Case::new();
    dir.run(&mut |step| {
        if step == Step::Replaced(0) {
            fs::remove_file(dir.0.join(DEP))?;
        }
        Ok(())
    })
    .unwrap_err();
    dir.check(MAIN, TEXT);
    dir.check(EXTRA, HELPER);
    assert!(!dir.0.join(DEP).exists());
}

#[test]
fn failed_partial_write_and_reverse_rollback_preserve_external_edits() {
    let dir = Case::new();
    let mut trace = vec![];
    let mut files = Value::Null;
    let error = commit_with(
        &dir.snapshot(),
        &edits(),
        &mut |step| {
            match step {
                Step::Writing(1) => return Err(io::Error::other("disk full")),
                Step::Rollback(n) => {
                    trace.push(n);
                    if n == 0 {
                        fs::write(dir.0.join(MAIN), "external")?;
                    }
                }
                _ => (),
            }
            Ok(())
        },
        &mut files,
    )
    .unwrap_err();
    assert_eq!(trace, [1, 0]);
    assert!(
        error.contains(MAIN) && error.contains(EXTRA) && error.contains(".bak"),
        "{error}"
    );
    assert_eq!(files[0]["status"], "rollback_failed");
    assert_eq!(files[1]["status"], "rolled_back");
    dir.check(MAIN, "external");
    dir.check(EXTRA, HELPER);
    dir.check(files[0]["backup"].as_str().unwrap(), TEXT);
}

#[test]
fn replaced_backup_with_identical_bytes_is_never_removed() {
    let dir = Case::new();
    let mut files = Value::Null;
    let error = commit_with(
        &dir.snapshot(),
        &edits(),
        &mut |step| {
            if step == Step::FinalCheck {
                for entry in fs::read_dir(dir.0.join("src/app"))? {
                    let path = entry?.path();
                    if path.extension().is_some_and(|ext| ext == "bak")
                        && fs::read(&path)? == TEXT.as_bytes()
                    {
                        fs::rename(&path, dir.0.join("saved"))?;
                        fs::write(path, TEXT)?;
                        break;
                    }
                }
            }
            Ok(())
        },
        &mut files,
    )
    .unwrap_err();
    assert!(error.contains(".bak"), "{error}");
    dir.check(files[0]["backup"].as_str().unwrap(), TEXT);
    dir.check("saved", TEXT);
    assert_eq!(files[0]["status"], "applied");
    assert_eq!(files[1]["status"], "applied");
}
