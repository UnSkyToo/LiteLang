use super::*;
use navigation::{SUM, sums};

fn edit(start: usize, end: usize, to: &str) -> Value {
    json!({"start":start, "end":end, "replacement":to, "group":"one"})
}

fn patch(v: &Value, file: &str, edits: &[Value]) -> Value {
    json!({"version":1, "base_snapshot":token(&v["snapshot"]), "files":[{
        "file":file, "original_fingerprint":fingerprint(v,file), "edits":edits
    }]})
}

fn candidate(case: &Case, changes: Value, status: i32) -> Value {
    case.write("changes.json", &changes.to_string());
    case.report(&["impact", MAIN, "--patch", "changes.json"], status)
}

#[test]
fn a17_potential_impact_distinguishes_indirect_callers_from_direct_sites() {
    let case = Case::project();
    let v = case.all("impact", &["--symbol", "first.Next"], 0);
    coverage(&v, "project", &["alpha", "beta"], true);
    assert_eq!(v["mode"], "potential");
    let callers = array(&v["callers"]);
    let indirect = callers
        .iter()
        .find(|row| row["caller"]["definition"]["file"] == B)
        .unwrap();
    assert_eq!(indirect["review"], "indirect");
    location(
        &indirect["path"][0]["site"],
        BRIDGE,
        RUN.find("Next").unwrap(),
        4,
    );
    location(
        &indirect["path"][1]["site"],
        B,
        BETA.find("Run").unwrap(),
        3,
    );
    assert_eq!(
        callers
            .iter()
            .filter(|row| row["review"] == "direct")
            .count(),
        3
    );
    assert!(
        has_location(&v, BRIDGE, RUN.find("Next").unwrap(), 4),
        "{v}"
    );
    assert!(
        has_location(&v, A, ALPHA.find("Next(10)").unwrap(), 4),
        "{v}"
    );
    assert!(
        has_location(&v, A, ALPHA.find("Next(n)").unwrap(), 4),
        "{v}"
    );
    assert!(!has_location(
        &v["references"],
        B,
        BETA.rfind("Next").unwrap(),
        4
    ));
    assert!(
        has_location(&v, B, BETA.find("Run").unwrap(), 3)
            || has_location(&v, B, BETA.find("Main").unwrap(), 4),
        "{v}"
    );
}

#[test]
fn a17_added_required_argument_breaks_exactly_two_callers() {
    let case = sums();
    let base = case.report(&["references", MAIN, "--offset", "57"], 0);
    let pos = SUM.find(')').unwrap();
    let change = patch(&base, "math.lite", &[edit(pos, pos, ", bool trace")]);
    let v = candidate(&case, change, 1);
    let errors = array(&v["diagnostic_changes"]["added"]);
    assert_eq!(errors.len(), 2, "{v}");
    for (d, (start, end)) in errors.iter().zip([(52, 68), (81, 110)]) {
        assert_eq!(d["code"], "E0109");
        location(&d["primary"], MAIN, start, end - start);
    }
    assert_eq!(v["diagnostic_changes"]["removed"], json!([]));
    assert_eq!(v["unknown"][0]["target"], MAIN);
    assert_eq!(v["unknown"][0]["after_checked"], false);
    assert_eq!(v["effects"], Value::Null);
    assert!(
        contains(&v["contracts"], "trace") && contains(&v["contracts"], "bool"),
        "{v}"
    );
    case.report(&["check", MAIN], 0);
}

#[test]
fn a17_body_only_effect_and_reachable_gc_are_reported_without_running_code() {
    let case = sums();
    let base = case.report(&["definition", MAIN, "--offset", "57"], 0);
    let pos = SUM.find("return").unwrap();
    let insert = edit(pos, pos, "print(\"trace\"); ");
    let v = candidate(&case, patch(&base, "math.lite", &[insert]), 0);
    assert!(
        array(&v["effects"])
            .iter()
            .any(|row| row["before"]["io"] == json!([])
                && row["after"]["io"] == json!(["stdout"])
                && has_location(&row["after"], "math.lite", 8, 3)),
        "{v}"
    );
    assert_eq!(v["behavior_verified"], false);
    assert!(contains(&v["retest"], "output_protocol"), "{v}");
    assert_eq!(v["contracts"], json!([]));
    // Move only the body to a heap-using implementation, keeping the signature.
    let source = "mutable type Node { int Value; }\nint Work() { return 42; }\nint Main() { return Work(); }\n";
    let case = Case::new(MAIN, source);
    let base = case.report(
        &[
            "definition",
            MAIN,
            "--offset",
            &source.find("Work").unwrap().to_string(),
        ],
        0,
    );
    let pos = source.find("return 42;").unwrap();
    let change = patch(
        &base,
        MAIN,
        &[edit(
            pos,
            pos + 10,
            "var n = shared Node(42); return n.Value;",
        )],
    );
    let v = candidate(&case, change, 0);
    for name in ["Work", "Main"] {
        assert!(
            array(&v["effects"])
                .iter()
                .any(|row| row["before"]["requires_gc"] == false
                    && row["after"]["requires_gc"] == true
                    && row["after"]["instance"] == name),
            "{v}"
        );
    }
}

#[test]
fn a17_equal_length_alias_change_compiles_but_rebinds_unedited_calls() {
    let case = Case::project();
    let pos = ALPHA.find("first").unwrap();
    let at = ALPHA.find("Next(10)").unwrap();
    let base = case.all("references", &["--symbol", "first.Next"], 0);
    let change = patch(&base, A, &[edit(pos, pos + 5, "other")]);
    case.write("change.json", &change.to_string());
    let v = case.all("impact", &["--patch", "change.json"], 0);
    assert_eq!(v["affected_targets"], json!(["alpha"]));
    assert_eq!(v["checked_targets"], json!(["alpha", "beta"]));
    assert_eq!(v["diagnostics"], json!([]));
    for offset in [at, ALPHA.find("Next(n)").unwrap()] {
        assert!(
            array(&v["bindings"]).iter().any(|row| {
                let old = &row["before"];
                let new = &row["after"];
                has_location(old, A, offset, 4)
                    && has_location(new, A, offset, 4)
                    && has_location(&old["definition"], FIRST, 8, 4)
                    && has_location(&new["definition"], OTHER, 8, 4)
            }),
            "{v}"
        );
    }
    let current = case.all("definition", &["--file", A, "--offset", &at.to_string()], 0);
    location(&current["symbol"]["definition"], FIRST, 8, 4);
}

#[test]
fn a17_interface_and_constraint_edits_expose_contract_changes() {
    let source = navigation::INTERFACE;
    let case = Case::new(MAIN, source);
    let base = case.report(&["definition", MAIN, "--offset", "10"], 0);
    let insert = source.find('}').unwrap();
    let change = patch(&base, MAIN, &[edit(insert, insert, "int Size(); ")]);
    let v = candidate(&case, change, 1);
    assert!(contains(&v, "E1502"), "{v}");
    let source =
        "int Pick<T>(T a) where T : Equatable { return 1; }\nint Main() { return Pick(42); }";
    let case = Case::new(MAIN, source);
    let base = case.report(&["definition", MAIN, "--offset", "4"], 0);
    let at = source.find("Equatable").unwrap();
    let change = patch(&base, MAIN, &[edit(at, at + 9, "Key")]);
    let v = candidate(&case, change, 0);
    assert!(
        array(&v["contracts"])
            .iter()
            .any(|row| contains(&row["before"], "Equatable") && contains(&row["after"], "Key")),
        "{v}"
    );
}

#[test]
fn a17_parameter_permission_and_error_exit_change_without_a_caller() {
    let source = "mutable type Cell { mut int N; }\ntype Fault { int Code; }\n\
        int Read(Cell cell) { return cell.N; }\nint Main() { return 42; }\n";
    let case = Case::new(MAIN, source);
    let base = case.report(
        &[
            "definition",
            MAIN,
            "--offset",
            &source.find("Read").unwrap().to_string(),
        ],
        0,
    );
    let param = source.find("Cell cell").unwrap();
    let body = source.find("{ return cell").unwrap();
    let changes = patch(
        &base,
        MAIN,
        &[
            edit(param, param, "mut "),
            edit(body, body, "throws Fault "),
        ],
    );
    let v = candidate(&case, changes, 0);
    assert!(
        any(&v, |row| contains(&row["before"], "read")
            && contains(&row["after"], "mut")
            && !contains(&row["before"], "Fault")
            && contains(&row["after"], "Fault")),
        "{v}"
    );
}

#[test]
fn a19_external_changesets_are_read_only_and_validate_bytes_groups_and_paths() {
    let source = "\u{feff}// 中文🦀\r\nint Main() { return 42; }\r\n";
    let case = Case::new(MAIN, source);
    let base = case.report(
        &[
            "definition",
            MAIN,
            "--offset",
            &source.find("Main").unwrap().to_string(),
        ],
        0,
    );
    let at = source.find("42").unwrap();
    let good = edit(at, at + 2, "41");
    // An exact duplicate in one group does not conflict with itself.
    let valid = patch(&base, MAIN, &[good.clone(), good.clone()]);
    candidate(&case, valid.clone(), 0);
    case.offline(
        &["impact", MAIN, "--patch", "changes.json", "--apply"],
        &[2],
    );
    case.offline(&["fix", MAIN, "--patch", "changes.json", "--apply"], &[2]);
    let mut split_records = valid.clone();
    split_records["files"]
        .as_array_mut()
        .unwrap()
        .push(patch(&base, MAIN, &[edit(at + 1, at + 2, "5")])["files"][0].clone());
    case.write("changes.json", &split_records.to_string());
    case.offline(&["impact", MAIN, "--patch", "changes.json", "--json"], &[2]);
    let mut no_group = good.clone();
    no_group["group"] = json!("");

    let split = source.find('🦀').unwrap() + 1;
    for edits in [
        vec![no_group],
        vec![edit(split, split, "x")],
        vec![edit(source.len(), source.len() + 1, "")],
        vec![edit(at + 1, at, "")],
        vec![good.clone(), edit(at + 1, at + 2, "5")],
        vec![edit(at, at, "1"), edit(at, at, "2")],
    ] {
        let invalid = patch(&base, MAIN, &edits);
        case.write("changes.json", &invalid.to_string());
        case.offline(&["impact", MAIN, "--patch", "changes.json", "--json"], &[2]);
    }
    for (key, invalid) in [
        ("file", "../main.lite"),
        ("file", "std.io"),
        ("file", "unloaded.lite"),
        ("original_fingerprint", "stale"),
    ] {
        let mut change = valid.clone();
        change["files"][0][key] = json!(invalid);
        case.write("changes.json", &change.to_string());
        case.offline(&["impact", MAIN, "--patch", "changes.json", "--json"], &[2]);
    }
    case.write("changes.json", &valid.to_string());
    case.write(MAIN, &source.replace("42", "43"));
    case.offline(&["impact", MAIN, "--patch", "changes.json", "--json"], &[2]);
}

#[test]
fn a19_patch_snapshot_includes_the_unedited_dependency() {
    let case = sums();
    let base = case.report(&["references", MAIN, "--offset", "57"], 0);
    let change = patch(&base, MAIN, &[edit(57, 60, "Add")]);
    let invalid = candidate(&case, change, 1);
    assert!(
        contains(&invalid, "E0604") || contains(&invalid, "E0103"),
        "{invalid}"
    );
    case.write("other.lite", &SUM.replace("a + b", "a - b"));
    case.offline(&["impact", MAIN, "--patch", "changes.json", "--json"], &[2]);
}
