use super::*;

// Explicit LF bytes, independent of the checkout's line endings.
const ENTRY: &str =
    "import helper;\nint Main() {\n    let a = 1\n    let b = 2\n    return helper.Sum(a, b);\n}\n";
const SUM: &str = "pub int Sum(int a, int b) {\n    return a + b\n}\n";
pub(super) const DIVISOR: &str = "int Main() { let divisor = ; return 12 / divisor; }";

pub(super) fn example() -> Case {
    let case = Case::new(ENTRY);
    case.write(HELPER, SUM);
    case
}

fn fingerprint<'a>(plan: &'a Value, file: &str, source: &str) -> &'a str {
    let input = plan["inputs"]
        .as_array()
        .unwrap()
        .iter()
        .find(|input| input["file"] == file)
        .unwrap();
    assert_eq!(input["embedded"], false);
    assert_eq!(input["bytes"], source.len());
    let id = input["fingerprint"].as_str().unwrap();
    assert!(!id.is_empty());
    id
}

#[test]
fn a17_three_insertions_share_one_snapshot_and_a_second_apply_is_idle() {
    let case = example();
    let entry_stamp = case.mark(MAIN);
    let sum_stamp = case.mark(HELPER);
    let check = case.check_build(&["E0005"; 3]);
    let preview = case.preview(1);
    assert_eq!(preview["diagnostics"], check["diagnostics"]);
    assert_eq!(preview["inputs"].as_array().unwrap().len(), 2);
    assert_ne!(
        fingerprint(&preview, MAIN, ENTRY),
        fingerprint(&preview, HELPER, SUM)
    );
    let groups = preview["groups"].as_array().unwrap();
    assert_eq!(groups.len(), 3);
    assert_eq!(preview["skipped"], json!([]));
    assert_eq!(check["truncated"], false);
    let mut ids = std::collections::HashSet::new();
    let text = case.frontend(&["check", MAIN], 1);
    let text = String::from_utf8([text.stdout, text.stderr].concat()).unwrap();
    for (d, (file, at, token, found, line, column)) in errors(&preview).iter().zip([
        (HELPER, 44, 45, "}", 2, 17),
        (MAIN, 41, 46, "let", 3, 14),
        (MAIN, 55, 60, "return", 4, 14),
    ]) {
        assert!(ids.insert(d["id"].as_u64().unwrap()), "{d}");
        assert_eq!(d["phase"], "parser");
        assert_eq!(d["primary"], span(file, token, token + found.len()));
        assert_eq!(d["expected"], json!([";"]));
        assert_eq!(d["found"], found);
        assert_eq!(d["recovery"], "insert_missing_token");
        let mut location = span(file, at, at);
        location["reason"] = json!("insertion");
        assert!(d["related"].as_array().unwrap().contains(&location), "{d}");
        let fix = automatic(d);
        assert_eq!(fix["effects"], json!(["insert_delimiter"]));
        assert_eq!(fix["edits"], json!([insertion(file, at, ";")]));
        assert!(
            groups
                .iter()
                .any(|group| group["diagnostic"] == d["id"] && group["edits"] == fix["edits"])
        );
        assert!(text.contains(&format!("{file}:{line}:{column} ")), "{text}");
        assert!(text.contains(d["message"].as_str().unwrap()), "{text}");
    }
    let out = case.frontend(&["fix", MAIN], 1);
    let plan = String::from_utf8([out.stdout, out.stderr].concat()).unwrap();
    assert!(
        plan.contains(MAIN) && plan.contains(HELPER) && plan.contains(';'),
        "{plan}"
    );
    case.unchanged(MAIN, ENTRY, entry_stamp);
    case.unchanged(HELPER, SUM, sum_stamp);

    let fixed = ENTRY.replace("= 1\n", "= 1;\n").replace("= 2\n", "= 2;\n");
    let sum = SUM.replace("a + b\n", "a + b;\n");
    let changed = case.apply(0);
    assert_eq!(changed["applied"], true);
    assert_eq!(changed["groups"], preview["groups"]);
    assert_eq!(changed["inputs"], preview["inputs"]);
    case.expect(MAIN, &fixed);
    case.expect(HELPER, &sum);
    case.report(&["check", MAIN, "--no-gc"], 0);
    let a = case.mark(MAIN);
    let b = case.mark(HELPER);
    let again = case.apply(0);
    assert_eq!(again["applied"], false);
    assert_eq!(again["groups"], json!([]));
    assert_ne!(
        fingerprint(&again, MAIN, &fixed),
        fingerprint(&preview, MAIN, ENTRY)
    );
    assert_ne!(
        fingerprint(&again, HELPER, &sum),
        fingerprint(&preview, HELPER, SUM)
    );
    case.unchanged(MAIN, &fixed, a);
    case.unchanged(HELPER, &sum, b);
}

#[test]
fn a17_only_unambiguous_call_boundaries_can_be_closed() {
    let source = "int F(int x) { return x; }\nint Main() { return F(1; }\n";
    let case = Case::new(source);
    let preview = case.preview(1);
    let at = source.rfind(';').unwrap();
    assert_eq!(
        automatic(&errors(&preview)[0])["edits"],
        json!([insertion(MAIN, at, ")")])
    );
    case.apply(0);
    case.expect(MAIN, &source.replace("F(1;", "F(1);"));
    for bad in [
        source.replace("F(1;", "F(F(1;"),
        source.replace("F(1;", "F(1 2);"),
        source.replace("F(1; }", "F(1);"),
    ] {
        Case::new(&bad).no_automatic_fix(&bad, "E0005");
    }
}

#[test]
fn a17_no_guess_for_a_divisor_even_when_multiple_repairs_type_check() {
    let result = Case::new(DIVISOR).no_automatic_fix(DIVISOR, "E0005");
    let d = errors(&result);
    assert_eq!(d.len(), 1);
    assert_eq!(d[0]["fixes"], json!([]));
    assert_eq!(d[0]["expected"], json!(["expression"]));
    assert_eq!(d[0]["found"], ";");
    assert_eq!(d[0]["recovery"], "error_node");
    let at = DIVISOR.find(';').unwrap();
    assert_eq!(d[0]["primary"], span(MAIN, at, at + 1));
    for value in ["2", "3"] {
        let source = DIVISOR.replace("= ;", &format!("= {value};"));
        Case::new(&source).report(&["check", MAIN, "--no-gc"], 0);
    }
}

#[test]
fn a17_never_choose_data_permissions_ownership_or_failure_policy() {
    for (code, source) in [
        (
            "E1401",
            "int Main() { var x = 41; if (true) { let x = x + 1; return x; } return x; }",
        ),
        ("E1101", "int Main() { let x = None; return 0; }"),
        (
            "E1101",
            "int? Value() { return 1; } int Main() { return 0; }",
        ),
        ("E0202", "int Main() { let x = 0; x = 1; return x; }"),
        (
            "E0201",
            "void Touch(mut int n) {} int Main() { let x = 0; Touch(mut x); return x; }",
        ),
        (
            "E0203",
            "int Main() { var b = StringBuilder(); let copy = b; return 0; }",
        ),
        (
            "E0206",
            "void Take(move StringBuilder b) {} int Main() { var b = StringBuilder(); Take(b); return 0; }",
        ),
        (
            "E0205",
            r#"int Main() { var b = StringBuilder(); let s = string.From(move b); b.Append("x"); return 0; }"#,
        ),
        (
            "E0902",
            "StringView Leak(string s) { let v = s.ViewBytes(0,1); return v; } int Main() { return 0; }",
        ),
        (
            "E0801",
            "enum E { Bad } int F() throws E { throw E.Bad; } int Main() { return F(); }",
        ),
        (
            "E1202",
            "type Pair { int A; int B; } int Main() { let Pair { A: x } = Pair(1,2); return x; }",
        ),
    ] {
        Case::new(source).no_automatic_fix(source, code);
    }
}

#[test]
fn a17_fix_does_not_publish_private_implementation_details() {
    let source = "import helper; int Main() { return helper.Value(); }";
    let private = "int Value() { return 1; }";
    let case = Case::new(source);
    case.write(HELPER, private);
    let stamp = case.mark(HELPER);
    case.no_automatic_fix(source, "E0604");
    case.unchanged(HELPER, private, stamp);
}

#[test]
fn a17_apply_is_exclusive_to_fix() {
    let case = example();
    for verb in ["check", "api", "build"] {
        case.report(&[verb, MAIN, "--apply"], 2);
        case.expect(MAIN, ENTRY);
        case.expect(HELPER, SUM);
    }
    case.frontend(&["fix", MAIN, "--apply"], 0);
    case.report(&["check", MAIN], 0);
}

#[test]
fn a18_batch_can_repair_both_modules_while_leaving_a_hole_unfilled() {
    let source = ENTRY.replace(
        "return helper.Sum(a, b);",
        "let divisor = ; return helper.Sum(a, b) / divisor;",
    );
    let case = Case::new(&source);
    case.write(HELPER, SUM);
    case.check_build(&["E0005"; 4]);
    let after = case.apply(1);
    let fixed = source.replace("= 1\n", "= 1;\n").replace("= 2\n", "= 2;\n");
    let sum = SUM.replace("a + b\n", "a + b;\n");
    case.expect(MAIN, &fixed);
    case.expect(HELPER, &sum);
    assert_eq!(errors(&after).len(), 1);
    let at = fixed.find("= ;").unwrap() + 2;
    assert_eq!(errors(&after)[0]["primary"], span(MAIN, at, at + 1));
    assert_eq!(errors(&after)[0]["fixes"], json!([]));
    case.no_automatic_fix(&fixed, "E0005");
    case.expect(HELPER, &sum);
}

#[test]
fn a18_recheck_preserves_independent_errors_and_original_utf8_bytes() {
    let source = "\u{feff}// 注释和换行\r\nint Main() {\r\n    let s = \"中文🦀\"  // ; 保留\r\n    return unbound;\r\n}\r\n";
    let case = Case::new(source);
    let preview = case.preview(1);
    let at = source.find("  //").unwrap();
    assert_eq!(
        automatic(&errors(&preview)[0])["edits"],
        json!([insertion(MAIN, at, ";")])
    );
    assert_eq!(errors(&preview)[1]["code"], "E0103");
    case.expect(MAIN, source);
    let after = case.apply(1);
    let fixed = source.replace("  //", ";  //");
    case.expect(MAIN, &fixed);
    let remaining = case.check_build(&["E0103"]);
    assert_eq!(after["diagnostics"], remaining["diagnostics"]);
    let at = fixed.find("unbound").unwrap();
    assert_eq!(errors(&remaining)[0]["primary"], span(MAIN, at, at + 7));
}

#[test]
fn a18_apply_reloads_the_project_and_never_follows_an_old_preview() {
    let case = example();
    case.preview(1);
    let source =
        "import std.ascii;\nint Main() { if (ascii.IsDigit(b'1')) { return 4; } return 0 }\n";
    case.write(MAIN, source);
    for name in ["ascii.lite", "std.ascii.lite", "unloaded.lite"] {
        case.write(name, SUM);
    }
    let plan = case.apply(0);
    let inputs = plan["inputs"].as_array().unwrap();
    assert!(
        inputs
            .iter()
            .any(|i| i["file"] == "std.ascii" && i["embedded"] == true)
    );
    assert_eq!(inputs.iter().filter(|i| i["embedded"] == false).count(), 1);
    assert_eq!(plan["files"].as_array().unwrap().len(), 1);
    assert_eq!(plan["files"][0]["file"], MAIN);
    case.expect(MAIN, &source.replace("0 }", "0; }"));
    for name in [HELPER, "ascii.lite", "std.ascii.lite", "unloaded.lite"] {
        case.expect(name, SUM);
    }
    case.report(&["fix", "std.ascii", "--apply"], 2);
    case.expect("std.ascii.lite", SUM);
}

#[test]
fn a18_no_gc_option_survives_rechecking() {
    let source = "mutable type Node { int Id; } int Main() { let n = shared Node(1); return 0 }";
    let fixed = source.replace("0 }", "0; }");
    let control = Case::new(&fixed);
    control.report(&["check", MAIN], 0);
    let strict = control.check_build(&["E0501"]);
    let case = Case::new(source);
    let before = case.report(&["check", MAIN, "--no-gc"], 1);
    assert!(errors(&before).iter().any(|d| d["code"] == "E0005"));
    if errors(&before).iter().any(|d| d["code"] == "E0501") {
        let after = case.apply(1);
        case.expect(MAIN, &fixed);
        assert_eq!(after["diagnostics"], strict["diagnostics"]);
    } else {
        // If syntax errors blocked reachability analysis, E0501 is a new
        // diagnostic during validation and the entire write must be refused.
        let after = case.report(&["fix", MAIN, "--apply", "--no-gc"], 2);
        assert_eq!(after["validation"]["diagnostics"], strict["diagnostics"]);
        assert_eq!(after["applied"], false);
        assert!(
            errors(&after).iter().any(|d| d["code"] == "E9002"),
            "{after}"
        );
        case.expect(MAIN, source);
    }
}

#[test]
fn a18_external_hard_link_to_the_entry_rejects_the_whole_batch() {
    let case = example();
    let outside = case.0.join("entry-alias.lite");
    fs::hard_link(case.dir().join(MAIN), &outside).unwrap();
    let result = case.report(&["fix", MAIN, "--apply"], 2);
    assert!(
        errors(&result).iter().any(|d| d["code"] == "E9002"),
        "{result}"
    );
    case.expect(MAIN, ENTRY);
    case.expect(HELPER, SUM);
    assert_eq!(fs::read(&outside).unwrap(), ENTRY.as_bytes());
}

#[test]
fn a18_truncated_diagnostics_must_block_edits_even_in_another_module() {
    let source = format!(
        "import helper;\nint Main() {{\n{}return 0;\n}}\n",
        (0..128)
            .map(|n| format!("let x{n} = ;\n"))
            .collect::<String>()
    );
    let case = Case::new(&source);
    case.write(HELPER, SUM);
    let check = case.report(&["check", MAIN], 1);
    assert_eq!(check["truncated"], true, "{check}");
    let stamp = case.mark(HELPER);
    let output = case
        .command(&["fix", MAIN, "--apply", "--json"])
        .output()
        .unwrap();
    let result: Value = serde_json::from_slice(&output.stdout).unwrap();
    match output.status.code() {
        Some(1) => assert_eq!(result["truncated"], true, "{result}"),
        Some(2) => assert!(
            errors(&result).iter().any(|d| d["code"] == "E9002"),
            "{result}"
        ),
        _ => panic!("unexpected truncated result: {output:?}"),
    }
    case.expect(MAIN, &source);
    case.unchanged(HELPER, SUM, stamp);
}

#[cfg(any(unix, windows))]
#[test]
fn a18_link_to_a_module_outside_the_project_is_not_an_edit_target() {
    let source = "import helper; int Main() { return helper.Sum(1, 2); }";
    let case = Case::new(source);
    let outside = case.0.join("outside.lite");
    let link = case.dir().join(HELPER);
    fs::write(&outside, SUM).unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(&outside, &link).unwrap();
    #[cfg(windows)]
    if let Err(error) = std::os::windows::fs::symlink_file(&outside, &link) {
        // Windows can require SeCreateSymbolicLinkPrivilege. Exercise an
        // external file identity on the same volume even without that right.
        assert_eq!(error.raw_os_error(), Some(1314), "{error}");
        fs::hard_link(&outside, &link).unwrap();
    }
    let output = case
        .command(&["fix", MAIN, "--apply", "--json"])
        .output()
        .unwrap();
    let result: Value = serde_json::from_slice(&output.stdout).unwrap();
    // The module loader may reject the import before the writer sees it.
    let code = match output.status.code() {
        Some(1) => "E0601",
        Some(2) => "E9002",
        _ => panic!("unexpected link acceptance: {output:?}"),
    };
    assert!(
        errors(&result).iter().any(|d| d["code"] == code),
        "{result}"
    );
    case.expect(MAIN, source);
    case.expect(HELPER, SUM);
    assert_eq!(fs::read(&outside).unwrap(), SUM.as_bytes());
}
