use super::*;

pub(super) const RENAME: &[&str] = &["--symbol", "first.Next", "--to", "Advance"];

fn apply(case: &Case, id: &str) -> Value {
    case.all(
        "rename",
        &[RENAME, &["--allow-public", "--apply", "--plan-id", id]].concat(),
        0,
    )
}

fn preview(case: &Case) -> Value {
    let plan = case.all("rename", RENAME, 0);
    assert_eq!(plan["applied"], false);
    assert_eq!(plan["external_callers"], "unverified", "{plan}");
    assert_eq!(plan["affected_targets"], json!(["alpha", "beta"]));
    assert!(contains(&plan["apply_blocked"], "--allow-public"));
    coverage(&plan, "project", &["alpha", "beta"], true);
    let changes = &plan["changeset"];
    assert_eq!(changes["version"], 1);
    assert_eq!(token(&changes["base_snapshot"]), token(&plan["snapshot"]));
    let mut actual = Vec::new();
    for file in array(&changes["files"]) {
        let name = token(&file["file"]);
        assert_eq!(file["original_fingerprint"], fingerprint(&plan, name));
        for edit in array(&file["edits"]) {
            let start = edit["start"].as_u64().unwrap() as usize;
            assert_eq!(edit["end"], start + 4);
            assert_eq!(edit["replacement"], "Advance");
            actual.push((name, start));
        }
    }
    actual.sort_unstable();
    assert_eq!(
        actual,
        [
            (BRIDGE, RUN.find("Next").unwrap()),
            (A, ALPHA.find("Next(10)").unwrap()),
            (A, ALPHA.find("Next(n)").unwrap()),
            (FIRST, 8),
        ]
    );
    plan
}

pub(super) fn advance(case: &Case) {
    let plan = preview(case);
    let id = token(&plan["plan_id"]);
    assert_eq!(case.all("rename", RENAME, 0)["plan_id"], id);
    let before = tree(&case.0);
    let applied = apply(case, id);
    assert_eq!(applied["applied"], true);
    case.expect(FIRST, &OPS.replace("Next", "Advance"));
    case.expect(
        BRIDGE,
        "import first;\npub int Run() { return first.Advance(41); }\n",
    );
    case.expect(
        A,
        &ALPHA
            .replace("Next(10)", "Advance(10)")
            .replace("Next(n)", "Advance(n)"),
    );
    case.expect(B, BETA);
    case.expect(OTHER, SECOND);
    case.expect("lite.toml", MANIFEST);
    let after = tree(&case.0);
    for path in [OTHER, B, "lite.toml"] {
        let path = &case.0.join(path);
        assert_eq!(after[path], before[path], "{path:?}");
    }
    case.all("check", &[], 0);
}

#[test]
fn a19_exported_rename_changeset_roundtrips_only_as_an_impact_candidate() {
    let case = Case::project();
    let plan = preview(&case);
    case.write("edits.json", &plan["changeset"].to_string());
    let review = case.all("impact", &["--patch", "edits.json"], 0);
    assert_eq!(review["snapshot"], plan["snapshot"]);
    case.offline(
        &[
            "rename",
            "--project",
            "lite.toml",
            "--all-targets",
            "--patch",
            "edits.json",
            "--allow-public",
            "--apply",
            "--plan-id",
            token(&plan["plan_id"]),
        ],
        &[2],
    );
}

#[test]
fn a18_project_preview_applies_only_bound_calls_including_interpolation() {
    let case = Case::project();
    advance(&case);
    let d = case.all(
        "definition",
        &[
            "--file",
            B,
            "--offset",
            &BETA.rfind("Next").unwrap().to_string(),
        ],
        0,
    );
    location(&d["symbol"]["definition"], OTHER, 8, 4);
    let d = case.all(
        "definition",
        &[
            "--file",
            BRIDGE,
            "--offset",
            &RUN.find("Next").unwrap().to_string(),
        ],
        0,
    );
    location(&d["symbol"]["definition"], FIRST, 8, 7);
}

#[test]
fn a18_only_the_confirmed_public_plan_for_all_targets_can_apply() {
    let case = Case::project();
    let plan = preview(&case);
    let id = token(&plan["plan_id"]);
    let base: &[&str] = &["rename", "--project", "lite.toml", "--all-targets"];
    case.offline(
        &[
            base,
            RENAME,
            &["--no-gc", "--apply", "--allow-public", "--plan-id", id],
        ]
        .concat(),
        &[2],
    );
    case.offline(
        &[base, RENAME, &["--apply", "--plan-id", id]].concat(),
        &[1, 2],
    );
    case.offline(
        &[base, RENAME, &["--apply", "--allow-public"]].concat(),
        &[2],
    );
    case.offline(
        &[
            base,
            &[
                "--symbol",
                "first.Next",
                "--to",
                "Different",
                "--apply",
                "--allow-public",
                "--plan-id",
                id,
            ],
        ]
        .concat(),
        &[2],
    );

    let target = ["rename", "--project", "lite.toml", "--target", "alpha"];
    let one = case.report(&[&target[..], RENAME].concat(), 0);
    coverage(&one, "target", &["alpha"], true);
    assert!(contains(&one["apply_blocked"], "beta"));
    let one_id = token(&one["plan_id"]);
    assert_ne!(id, one_id);
    case.offline(
        &[
            &target[..],
            RENAME,
            &["--apply", "--allow-public", "--plan-id", one_id],
        ]
        .concat(),
        &[1, 2],
    );

    let file = Case::new(MAIN, "import first; int Main() { return first.Next(41); }");
    file.write("first.lite", OPS);
    let args = [&["rename", MAIN][..], RENAME].concat();
    let plan = file.report(&args, 0);
    assert_eq!(plan["external_callers"], "unverified");
    file.offline(
        &[
            &args[..],
            &[
                "--apply",
                "--allow-public",
                "--plan-id",
                token(&plan["plan_id"]),
            ],
        ]
        .concat(),
        &[1, 2],
    );
}

fn edit(case: &Case, at: usize, to: &str, expected: &str) {
    let offset = at.to_string();
    let args = ["rename", MAIN, "--offset", &offset, "--to", to];
    let plan = case.report(&args, 0);
    assert_eq!(plan["applied"], false);
    let result = case.report(
        &[
            &args[..],
            &["--apply", "--plan-id", token(&plan["plan_id"])],
        ]
        .concat(),
        0,
    );
    assert_eq!(result["applied"], true);
    case.expect(MAIN, expected);
    case.report(&["check", MAIN], 0);
}

#[test]
fn a18_parameter_local_and_private_function_are_distinct_across_scopes() {
    let source =
        "int Add(int n) { return n + 1; }\nint Main() { var n = 40; n = Add(n); return Add(n); }";
    let case = Case::new(MAIN, source);
    let step1 = "int Add(int number) { return number + 1; }\nint Main() { var n = 40; n = Add(n); return Add(n); }";
    edit(&case, source.find("n +").unwrap(), "number", step1);
    let step2 = "int Add(int number) { return number + 1; }\nint Main() { var item = 40; item = Add(item); return Add(item); }";
    edit(&case, step1.find("n = Add").unwrap(), "item", step2);
    edit(
        &case,
        step2.rfind("Add").unwrap(),
        "Increment",
        &step2.replace("Add", "Increment"),
    );
}

#[test]
fn a18_conflicts_capture_reserved_names_and_partial_coverage_do_not_write() {
    let case = Case::project();
    let conflict = case.all("rename", &["--symbol", "first.Next", "--to", "Offset"], 1);
    assert!(
        contains(&conflict["candidate_diagnostics"], "E0101"),
        "{conflict}"
    );
    let old = preview(&case);
    case.write(B, &BETA.replace("bridge.Run()", "missing"));
    let plan = case.all("rename", RENAME, 1);
    coverage(&plan, "project", &["alpha", "beta"], false);
    assert_ne!(plan["applied"], true);
    stale(&case, token(&old["plan_id"]));

    let source = "int Main() { let x = 10; if (true) { let y = 32; return x; } return 0; }";
    let case = Case::new(MAIN, source);
    case.report(&["check", MAIN], 0);
    let y = source.find("y =").unwrap().to_string();
    for (at, to) in [(&y[..], "x"), (&y, "return"), ("4", "Start")] {
        case.offline(
            &["rename", MAIN, "--offset", at, "--to", to, "--json"],
            &[1, 2],
        );
    }
}

#[test]
fn a18_shorthand_never_changes_the_selected_field() {
    let source =
        "type Item { int Code; } int Main() { let Item { Code } = Item(42); return Code; }";
    let case = Case::new(MAIN, source);
    let offset = source.rfind("Code").unwrap().to_string();
    let args = ["rename", MAIN, "--offset", &offset, "--to", "value"];
    let preview = case.offline(&[&args[..], &["--json"]].concat(), &[0, 1]);
    let plan: Value = serde_json::from_slice(&preview.stdout).unwrap();
    assert_ne!(plan["applied"], true);
    // A tool unable to prove field identity must keep this preview read-only.
    if let Some(id) = plan["plan_id"].as_str() {
        let before = tree(&case.0);
        let out = case.offline(
            &[&args[..], &["--apply", "--plan-id", id]].concat(),
            &[0, 1, 2],
        );
        if out.status.success() {
            case.expect(MAIN, "type Item { int Code; } int Main() { let Item { Code: value } = Item(42); return value; }");
            case.report(&["check", MAIN], 0);
        } else {
            assert_eq!(tree(&case.0), before);
        }
    } else {
        assert!(!preview.status.success(), "{plan}");
        assert!(!array(&plan["diagnostics"]).is_empty(), "{plan}");
        case.offline(
            &[&args[..], &["--apply", "--plan-id", "unverified"]].concat(),
            &[2],
        );
    }
}

#[test]
fn a18_explicit_destructuring_renames_only_the_local_target() {
    let source =
        "type Item { int Code; } int Main() { let Item { Code: Code } = Item(42); return Code; }";
    let case = Case::new(MAIN, source);
    edit(
        &case,
        source.rfind("Code").unwrap(),
        "value",
        "type Item { int Code; } int Main() { let Item { Code: value } = Item(42); return value; }",
    );
}

#[test]
fn a18_equal_length_import_rebinds_and_invalidates_the_plan() {
    let case = Case::project();
    let plan = preview(&case);
    let pos = ALPHA.find("Next(10)").unwrap().to_string();
    let args = ["--file", A, "--offset", &pos];
    let old = case.all("definition", &args, 0);
    location(&old["symbol"]["definition"], FIRST, 8, 4);
    let switched = ALPHA.replace("first as", "other as");
    assert_eq!(ALPHA.len(), switched.len());
    case.write(A, &switched);
    let new = case.all("definition", &args, 0);
    location(&new["symbol"]["definition"], OTHER, 8, 4);
    assert_ne!(old["snapshot"], new["snapshot"]);
    assert_ne!(fingerprint(&old, A), fingerprint(&new, A));
    stale(&case, token(&plan["plan_id"]));
}

pub(super) fn stale(case: &Case, id: &str) {
    case.offline(
        &[
            &["rename", "--project", "lite.toml", "--all-targets"][..],
            RENAME,
            &["--allow-public", "--apply", "--plan-id", id, "--json"],
        ]
        .concat(),
        &[2],
    );
}
