//! Exercise the real loader and transaction on disposable sources. No LLVM,
//! no execution of the candidate, and no modifications to the fixture tree.
use super::*;
use crate::{fix, impact, rename};
use lite::analysis::{self, Query};

const FILE: &str = "main.lite";
const PICK: &str = "T Pick<T>(T a, T b) { return a; }

int Other() { return 4200; }

int Main() {
    let value = Pick(b'A', 66);
    return value;
}
";

impl Case {
    fn isolated(files: &[(&str, &str)]) -> Self {
        static ID: AtomicUsize = AtomicUsize::new(0);
        let parent = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target/v05/changes");
        fs::create_dir_all(&parent).unwrap();
        let case = loop {
            let root = parent.join(format!(
                "试验 {}-{}",
                std::process::id(),
                ID.fetch_add(1, Ordering::Relaxed)
            ));
            match fs::create_dir(&root) {
                Ok(()) => break Self(root),
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(e) => panic!("{e}"),
            }
        };
        for &(name, text) in files {
            let path = case.0.join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        }
        case
    }

    fn analyze(&self, target: Option<&str>) -> Analysis {
        let project = self.0.join("lite.toml").is_file();
        let request = Request {
            entry: self
                .0
                .join(if project { "lite.toml" } else { FILE })
                .to_str()
                .unwrap()
                .into(),
            project,
            target: target.map(str::to_owned),
            all: project && target.is_none(),
            no_gc: true,
            ..Default::default()
        };
        let mut a = analysis::analyze(&request, &Overlay::new()).unwrap();
        fix::classify(&mut a.diagnostics);
        a
    }

    fn compare(&self, file: &str, start: usize, end: usize, text: &str, code: u8) -> Value {
        let a = self.analyze(None);
        let s = &a.snapshot;
        let f = &s.files[s.file(file).unwrap()];
        let changes = json!({"version":1,"base_snapshot":s.fingerprint,
            "files":[{"file":file,"original_fingerprint":f.fingerprint,"edits":[
                {"start":start,"end":end,"replacement":text,"group":"review"}]}]});
        let path = self.0.join("candidate.json");
        fs::write(&path, changes.to_string()).unwrap();
        let q = Query {
            kind: "impact".into(),
            patch: Some(path.to_str().unwrap().into()),
            json_version: Some(2),
            ..Default::default()
        };
        let (status, v) = impact::run(&a, &q).unwrap();
        assert_eq!(status, code, "{v}");
        assert_eq!(v["behavior_verified"], false);
        assert_eq!(v["execution"], "not_run");
        self.check(file, &f.text);
        v
    }
}

#[test]
fn failed_pick_baseline_reports_two_distinct_candidates_without_authorizing_either() {
    let case = Case::isolated(&[(FILE, PICK)]);
    assert_eq!(PICK.len(), 130);
    for (start, end, text, ty) in [(98, 98, "<int>", "int"), (105, 107, "b'B'", "byte")] {
        let v = case.compare(FILE, start, end, text, 1);
        assert_eq!(v["before_ok"], false);
        assert_eq!(v["after_ok"], true);
        assert_eq!(v["diagnostic_changes"]["removed"][0]["code"], "E1002");
        assert!(v["diagnostic_changes"]["removed"][0]["diagnostic_ref"].is_string());
        assert_eq!(v["diagnostic_changes"]["added"], json!([]));
        assert_eq!(v["unknown"][0]["before_checked"], false);
        assert_eq!(v["unknown"][0]["after_checked"], true);
        assert!(v["effects"].is_null() && v["actual_calls"].is_null());
        let name = format!("Pick<{ty}>");
        assert!(
            v["instances"]
                .as_array()
                .unwrap()
                .iter()
                .any(|r| r["before"]["status"] == "blocked"
                    && r["after"]["instance"] == name
                    && r["after"]["function_type_arguments"] == json!([ty])),
            "{v}"
        );
        assert!(
            v["known_calls"]
                .as_array()
                .unwrap()
                .iter()
                .any(|r| r["after"]["callee"] == name && r["after"]["site"]["start"] == 94)
        );
        assert!(
            v["types"]
                .as_array()
                .unwrap()
                .iter()
                .any(|r| r["after"]["kind"] == "local" && r["after"]["type"] == ty),
            "{v}"
        );
    }
    let invalid = case.compare(FILE, 98, 98, "<byte>", 1);
    assert_eq!(invalid["after_ok"], false);
    assert_eq!(invalid["diagnostic_changes"]["added"][0]["code"], "E0104");
    let shifted = case.compare(FILE, 0, 0, "// extra\n", 1);
    assert_eq!(shifted["diagnostic_changes"]["added"], json!([]));
    assert_eq!(shifted["diagnostic_changes"]["removed"], json!([]));
    let (code, v) = fix::project(&case.analyze(None), true).unwrap();
    assert_eq!(code, 1);
    assert_eq!(v["applied"], false);
    assert_eq!(v["groups"], json!([]));
    case.check(FILE, PICK);
}

#[test]
fn snapshot_transfer_and_stdout_are_static_obligations() {
    let source =
        "int Main() { var b = ListBuilder<int>(); b.Add(42); let xs = b.ToList(); return xs[0]; }";
    let case = Case::isolated(&[(FILE, source)]);
    let start = source.find("b.ToList").unwrap();
    let v = case.compare(
        FILE,
        start,
        start + "b.ToList()".len(),
        "List<int>.From(move b)",
        0,
    );
    assert!(
        v["costs"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["before"]["operation"] == "snapshot"
                && r["after"]["operation"] == "transfer"
                && r["after"]["copy"] == "no_element_copy"),
        "{v}"
    );
    assert!(
        v["permissions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["after"]["action"] == "move"),
        "{v}"
    );
    let at = source.find("return").unwrap();
    let v = case.compare(FILE, at, at, "print(\"trace\"); ", 0);
    assert!(
        v["effects"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["before"]["io"] == json!([]) && r["after"]["io"] == json!(["stdout"]))
    );
    assert!(
        v["retest"]
            .as_array()
            .unwrap()
            .contains(&json!("output_protocol"))
    );
}

fn rename_at(source: &str, name: &str, to: &str) -> Query {
    Query {
        kind: "rename".into(),
        offset: source.find(name),
        to: Some(to.into()),
        json_version: Some(2),
        ..Default::default()
    }
}

#[test]
fn rename_follows_read_and_write_capture_bindings_and_rechecks_plans() {
    let source = "int Other(int total) { return total; }
void Visit(borrow mut fn(int) -> void f) { f(42); }
int Main() { let limit = 20; var total = 0;
    Visit([limit, mut total] x => { if (x >= limit) { total += x; } });
    return total; } // total";
    for (use_at, from, to, edits) in [
        ("limit,", "limit", "threshold", 3),
        ("total]", "total", "sum", 4),
    ] {
        let case = Case::isolated(&[(FILE, source)]);
        let a = case.analyze(None);
        assert!(a.ok(), "{:?}", a.diagnostics);
        let q = rename_at(source, use_at, to);
        let (code, v) = rename::run(&a, &q).unwrap();
        assert_eq!(code, 0, "{v}");
        assert_eq!(
            v["changeset"]["files"][0]["edits"]
                .as_array()
                .unwrap()
                .len(),
            edits
        );
        let apply = Query {
            apply: true,
            plan_id: Some(v["plan_id"].as_str().unwrap().into()),
            ..q
        };
        for rejected in [
            Query {
                json_version: None,
                ..apply.clone()
            },
            Query {
                max_bytes: Some(1),
                ..apply.clone()
            },
            Query {
                cursor: Some("invalid".into()),
                ..apply.clone()
            },
        ] {
            assert!(rename::run(&a, &rejected).is_err());
            case.check(FILE, source);
        }
        let (code, v) = rename::run(&a, &apply).unwrap();
        assert_eq!(code, 0, "{v}");
        assert_eq!(v["applied"], true);
        let (first, rest) = source.split_once("int Main").unwrap();
        case.check(
            FILE,
            &format!("{first}int Main{}", rest.replacen(from, to, edits)),
        );
        assert!(case.analyze(None).ok());
        assert!(rename::run(&case.analyze(None), &apply).is_err());
    }
}

#[test]
fn multi_contract_dispatch_is_unique_but_cannot_authorize_rename() {
    for bounds in ["A, B", "B, A"] {
        let source = format!(
            "interface A {{ int Read(); }}
interface B {{ int Read(); }}
type X : A, B {{ pub int Read() {{ return 42; }} }}
int Get<T>(T item) where T : {bounds} {{ return item.Read(); }}
int Main() {{ return Get(X()); }}"
        );
        let case = Case::isolated(&[(FILE, &source)]);
        let a = case.analyze(None);
        assert!(a.ok(), "{:?}", a.diagnostics);
        for symbol in ["main.A", "main.B", "main.A.Read", "main.B.Read"] {
            let q = Query {
                kind: "impact".into(),
                symbol: Some(symbol.into()),
                ..Default::default()
            };
            let (status, v) = impact::run(&a, &q).unwrap();
            assert_eq!(status, 0, "{v}");
            let calls = v["actual_calls"].as_array().unwrap();
            assert_eq!(calls.len(), 1, "{symbol} {v}");
            assert_eq!(calls[0]["contracts"].as_array().unwrap().len(), 2);
            assert!(calls[0]["interface"].is_null());
        }
        let q = Query {
            offset: source.rfind("Read"),
            ..rename_at(&source, "Read", "Fetch")
        };
        let (code, v) = rename::run(&a, &q).unwrap();
        assert_eq!(code, 1);
        assert_eq!(v["candidates"].as_array().unwrap().len(), 2, "{v}");
        assert!(v["plan_id"].is_null());
        case.check(FILE, &source);
    }
}

#[test]
fn missing_capture_is_never_added_by_rename_or_fix() {
    let source = "int Apply(borrow fn(int) -> int f) { return f(2); }
int Main() { let base = 40; return Apply(x => x + base); }";
    let case = Case::isolated(&[(FILE, source)]);
    let a = case.analyze(None);
    assert!(a.diagnostics.iter().any(|d| d.code == "E1702"));
    let (code, v) = rename::run(&a, &rename_at(source, "base", "seed")).unwrap();
    assert_eq!(code, 1);
    assert!(v["plan_id"].is_null());
    let (code, v) = fix::project(&a, true).unwrap();
    assert_eq!(code, 1);
    assert_eq!(v["applied"], false);
    case.check(FILE, source);
}

#[test]
fn shared_dependency_tracks_each_target_and_cannot_hide_a_broken_entry() {
    let manifest = format!("{MANIFEST}other=\"other\"\n");
    let other = "src/other/main.lite";
    let case = Case::isolated(&[
        ("lite.toml", &manifest),
        (MAIN, TEXT),
        (DEP, MATH),
        (other, TEXT),
    ]);
    let at = MATH.find("return").unwrap();
    let v = case.compare(DEP, at, at, "print(\"trace\"); ", 0);
    assert_eq!(v["checked_targets"], json!(["app", "other"]));
    assert_eq!(v["affected_targets"], json!(["app", "other"]));
    for target in ["app", "other"] {
        assert!(
            v["effects"]
                .as_array()
                .unwrap()
                .iter()
                .any(|r| r["after"]["target"] == target && r["after"]["io"] == json!(["stdout"]))
        );
    }
    let q = Query {
        kind: "rename".into(),
        symbol: Some("math.Sum".into()),
        to: Some("Total".into()),
        allow_public: true,
        json_version: Some(2),
        ..Default::default()
    };
    let (status, preview) = rename::run(&case.analyze(None), &q).unwrap();
    assert_eq!(status, 0, "{preview}");
    let apply = Query {
        apply: true,
        plan_id: Some(preview["plan_id"].as_str().unwrap().into()),
        ..q
    };
    fs::write(case.0.join(other), TEXT.replace("Sum", "Bad")).unwrap();
    let a = case.analyze(None);
    assert!(a.checked.contains_key("app") && a.partial.contains_key("other"));
    assert!(rename::run(&a, &apply).is_err());
    case.check(MAIN, TEXT);
    case.check(DEP, MATH);
    fs::write(case.0.join(other), TEXT).unwrap();
    fs::write(case.0.join(EXTRA), HELPER).unwrap();
    assert!(rename::run(&case.analyze(None), &apply).is_err());
    case.check(DEP, MATH);
}

#[test]
fn loop_exit_and_reinitialization_need_separate_behavior_tests() {
    let source = "void Take(move ListBuilder<int> b, int n) { print($\"{n}\"); }
int Main() {
    var b = ListBuilder<int>();
    foreach (let n in [20, 22]) {
        Take(move b, n);
    }
    return 42;
}";
    let case = Case::isolated(&[(FILE, source)]);
    let at = source.find("n);").unwrap() + 3;
    for change in [" break;", " b = ListBuilder<int>();"] {
        let v = case.compare(FILE, at, at, change, 1);
        assert_eq!(v["after_ok"], true, "{v}");
        assert_eq!(v["diagnostic_changes"]["removed"][0]["code"], "E0205");
        assert!(
            v["permissions"]
                .as_array()
                .unwrap()
                .iter()
                .any(|row| row["before"]["action"] == "back_edge"),
            "{v}"
        );
        assert!(
            v["retest"]
                .as_array()
                .unwrap()
                .contains(&json!("output_protocol"))
        );
    }
    let (status, v) = fix::project(&case.analyze(None), true).unwrap();
    assert_eq!(status, 1);
    assert_eq!(v["applied"], false);
    case.check(FILE, source);
}

#[test]
fn owner_and_method_substitutions_survive_changes_to_the_return_type() {
    let source = "type Box<T> { T Value; U Choose<U>(U other) { return other; } }
int Main() { let x = Box<byte>(b'A'); return x.Choose<int>(42); }";
    let case = Case::isolated(&[(FILE, source)]);
    let start = source.find("Choose<int>").unwrap();
    let v = case.compare(
        FILE,
        start,
        start + "Choose<int>(42)".len(),
        "Choose<byte>(b'B')",
        0,
    );
    let edge = v["actual_calls"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["before"]["callee"] == "Box<byte>.Choose<int>")
        .unwrap_or_else(|| panic!("{v}"));
    assert_eq!(edge["after"]["owner_type_arguments"], json!(["byte"]));
    assert_eq!(edge["after"]["function_type_arguments"], json!(["byte"]));
    assert_eq!(edge["after"]["callee"], "Box<byte>.Choose<byte>");
}

#[test]
fn indirect_execution_is_separate_from_taking_an_address() {
    let source = "int Log(int n) { print(\"trace\"); return n; }
int Main() { let f = Log; return 42; }";
    let case = Case::isolated(&[(FILE, source)]);
    let at = source.find("42;").unwrap();
    let v = case.compare(FILE, at, at + 2, "f(42)", 0);
    assert!(
        v["instances"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["before"]["instance"] == "Log"
                && r["before"]["reachable"] == false
                && r["after"]["reachable"] == true),
        "{v}"
    );
    assert!(
        v["actual_calls"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["after"]["callee"] == "Log" && r["after"]["indirect"] == true),
        "{v}"
    );
    assert!(
        v["effects"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["after"]["instance"] == "Main"
                && r["before"]["io"] == json!([])
                && r["after"]["io"] == json!(["stdout"])),
        "{v}"
    );
}

#[test]
fn partial_program_keeps_local_evidence_without_fabricating_edges() {
    let source = "type Box<T> { T Value; T Get() { return this.Value; } }
int Other() { return true; }
int Main() { let x = Box<byte>(b'A'); return x.Get(); }";
    let case = Case::isolated(&[(FILE, source)]);
    let at = source.rfind("byte").unwrap();
    let v = case.compare(FILE, at, at + 4, "int", 1);
    assert_eq!(v["after_ok"], false);
    assert_eq!(v["diagnostic_changes"]["removed"], json!([]));
    assert!(
        v["types"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["before"]["conversion"] == "numeric_widening"
                && r["before"]["type"] == "byte"
                && r["after"]["type"] == "int"),
        "{v}"
    );
    assert_eq!(v["instances"], json!([]));
    assert!(v["actual_calls"].is_null());
}

#[test]
fn equal_length_import_switch_invalidates_a_local_plan() {
    let source = "import first as math; int Main() { let value = math.Sum(); return value; }";
    let case = Case::isolated(&[(FILE, source), ("first.lite", MATH), ("other.lite", MATH)]);
    let q = rename_at(source, "value", "answer");
    let (status, v) = rename::run(&case.analyze(None), &q).unwrap();
    assert_eq!(status, 0, "{v}");
    let apply = Query {
        apply: true,
        plan_id: Some(v["plan_id"].as_str().unwrap().into()),
        ..q
    };
    let updated = source.replace("first", "other");
    fs::write(case.0.join(FILE), &updated).unwrap();
    let next = case.analyze(None);
    assert!(next.ok(), "{:?}", next.diagnostics);
    assert!(rename::run(&next, &apply).is_err());
    case.check(FILE, &updated);
}

#[test]
fn captured_environment_and_calls_in_lambda_bodies_are_visible() {
    let source = "int Apply(borrow fn(int) -> int f) { return f(2); }
int Main() { let value = 40; return Apply(x => x + 40); }";
    let case = Case::isolated(&[(FILE, source)]);
    let at = source.find("x =>").unwrap();
    let v = case.compare(
        FILE,
        at,
        at + "x => x + 40".len(),
        "[value] x => { print(\"run\"); return x + value; }",
        0,
    );
    assert!(
        v["costs"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["after"]["allocation"] == "no_heap_for_environment"),
        "{v}"
    );
    assert!(
        v["permissions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["after"]["kind"] == "capture"
                && r["after"]["mode"] == "read"
                && r["after"]["definition"]["start"] == source.find("value").unwrap()),
        "{v}"
    );
    assert!(
        v["calls"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["after"]["callee"] == "print"),
        "{v}"
    );
    assert!(
        v["effects"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["after"]["instance"] == "Main" && r["after"]["io"] == json!(["stdout"])),
        "{v}"
    );
}

#[test]
fn invalid_shared_call_retains_target_specific_error_and_unknown_effects() {
    let manifest = format!("{MANIFEST}other=\"other\"\n");
    let other = "src/other/main.lite";
    let case = Case::isolated(&[
        ("lite.toml", &manifest),
        (MAIN, TEXT),
        (DEP, MATH),
        (other, TEXT),
    ]);
    let at = MATH.find(')').unwrap();
    let v = case.compare(DEP, at, at, "int required", 1);
    assert_eq!(v["checked_targets"], json!([]));
    assert_eq!(v["checks"].as_array().unwrap().len(), 2);
    for target in ["app", "other"] {
        assert!(
            v["diagnostic_changes"]["added"]
                .as_array()
                .unwrap()
                .iter()
                .any(|d| d["code"] == "E0109" && d["targets"] == json!([target])),
            "{v}"
        );
        assert!(
            v["unknown"]
                .as_array()
                .unwrap()
                .iter()
                .any(|r| r["target"] == target
                    && r["after_checked"] == false
                    && r["effects"].is_null())
        );
    }
    assert!(v["actual_calls"].is_null());
    assert!(v["effects"].is_null());
}
