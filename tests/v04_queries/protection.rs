use super::*;

const FIX: &[&str] = &["fix", "--project", "lite.toml", "--target", "alpha"];
const BROKEN: &str = "import first;\npub int Run() { return first.Next(41) }\n";

#[test]
fn a19_plan_covers_unedited_inputs_manifest_and_directory_members() {
    let extra = "src/first/extra.lite";
    for change in ["dependency", "manifest", "add", "remove"] {
        let case = Case::project();
        if change == "remove" {
            case.write(extra, "int Spare() { return 1; }");
        }
        let plan = case.all("rename", rename::RENAME, 0);
        match change {
            "dependency" => case.write(OTHER, &SECOND.replace("+ 2", "+ 3")),
            "manifest" => case.write("lite.toml", &MANIFEST.replace("sample", "edited")),
            "add" => case.write(extra, "int Spare() { return 1; }"),
            "remove" => fs::remove_file(case.0.join(extra)).unwrap(),
            _ => unreachable!(),
        }
        case.all("check", &[], 0);
        rename::stale(&case, token(&plan["plan_id"]));
    }
}

#[test]
fn a19_file_mode_still_migrates_propagation_and_preserves_raw_bytes() {
    let old = "\u{feff}// 中文\r\ntype Fault { int Code; }\r\ntype Item { int Size; }\r\n\
        Item Read() throws Fault { return Item(42); }\r\n\
        int Size() throws Fault { return Read()?.Size; }\r\n\
        int Main() { return match (Size()) { Ok(n) => n, Err(e) => e.Code }; }\r\n";
    let case = Case::new(MAIN, old);
    let preview = case.report(&["fix", MAIN], 1);
    assert_eq!(preview["diagnostics"][0]["code"], "E1102");
    assert_eq!(array(&preview["groups"]).len(), 1);
    assert_eq!(array(&preview["groups"][0]["edits"]).len(), 2);
    assert_eq!(case.report(&["fix", MAIN, "--apply"], 0)["applied"], true);
    case.expect(MAIN, &old.replace("Read()?.Size", "(Read()?).Size"));
    case.report(&["check", MAIN, "--no-gc"], 0);
}

#[test]
fn a19_file_mode_does_not_guess_data() {
    let source = "int Main() { let divisor = ; return 12 / divisor; }";
    let case = Case::new(MAIN, source);
    let result = case.report(&["fix", MAIN, "--apply"], 1);
    assert_eq!(result["applied"], false);
    assert_eq!(result["groups"], json!([]));
    let error = &result["diagnostics"][0];
    assert_eq!(error["code"], "E0005");
    assert_eq!(error["fixes"], json!([]));
    location(&error["primary"], MAIN, source.find(';').unwrap(), 1);
}

#[test]
fn a19_selected_fix_repairs_shared_source_but_leaves_other_target_alone() {
    let case = Case::project();
    case.write(BRIDGE, BROKEN);
    case.write(A, &ALPHA.replace("Run();", "Run()"));
    let other = BETA.replace("Run());", "Run())");
    case.write(B, &other);
    let before = tree(&case.0);
    let preview = case.report(FIX, 1);
    assert_eq!(preview["applied"], false);
    assert_eq!(array(&preview["groups"]).len(), 2);
    assert_eq!(preview["targets"], json!(["alpha"]));
    let result = case.report(&[FIX, &["--apply"]].concat(), 0);
    assert_eq!(result["applied"], true);
    assert_eq!(result["validated_targets"], json!(["alpha", "beta"]));
    case.expect(A, ALPHA);
    case.expect(BRIDGE, RUN);
    case.expect(B, &other);
    let after = tree(&case.0);
    assert_eq!(after.len(), before.len());
    for (file, state) in before {
        if !file.ends_with(A) && !file.ends_with(BRIDGE) {
            assert_eq!(after[&file], state, "{file:?}");
        }
    }
    case.report(&["check", "--project", "lite.toml", "--target", "alpha"], 0);
    case.report(&["check", "--project", "lite.toml", "--target", "beta"], 1);
    let again = case.report(&[FIX, &["--apply"]].concat(), 0);
    assert_eq!(again["applied"], false);
    assert_eq!(after, tree(&case.0));
    case.all("fix", &["--apply"], 0);
    case.expect(B, BETA);
    case.all("check", &[], 0);
}

#[test]
fn a19_selected_fix_refuses_new_gc_failure_in_unselected_target() {
    let case = Case::project();
    case.write(
        B,
        "import bridge;\nmutable type Node { int Id; }\n\
        int Main() { let n = shared Node(1); return bridge.Run(); }",
    );
    let check = [
        "check",
        "--project",
        "lite.toml",
        "--target",
        "beta",
        "--no-gc",
    ];
    // Control: beta would reach a GC requirement after the shared ';' repair.
    let fixed = case.report(&check, 1);
    assert!(contains(&fixed, "E0501"), "{fixed}");
    case.write(BRIDGE, BROKEN);
    let before = case.report(&check, 1);
    assert!(contains(&before, "E0005"), "{before}");
    let args = [FIX, &["--no-gc", "--apply", "--json"]].concat();
    if contains(&before, "E0501") {
        // A checker that already proved this failure may retain it unchanged.
        let out = case.offline(&args, &[0]);
        let result: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(result["applied"], true);
        case.expect(BRIDGE, RUN);
        case.report(&check, 1);
    } else {
        let out = case.offline(&args, &[2]);
        let denied: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(denied["applied"], false);
        assert!(contains(&denied["diagnostics"], "E9002"), "{denied}");
        assert!(
            contains(&denied["validation"]["diagnostics"], "E0501"),
            "{denied}"
        );
    }
}

#[test]
fn a19_selected_fix_requires_coverage_of_beta_before_any_write() {
    let case = Case::project();
    case.write(BRIDGE, BROKEN);
    let flood: String = (0..130).map(|i| format!("let bad{i} = ;\n")).collect();
    case.write(B, &BETA.replace("print(", &format!("{flood}print(")));
    case.report(FIX, 1);
    case.offline(&[FIX, &["--apply", "--json"]].concat(), &[1, 2]);
}

#[test]
fn a19_hard_link_blocks_both_writers_and_keeps_every_file() {
    let case = Case::project();
    let plan = case.all("rename", rename::RENAME, 0);
    fs::hard_link(case.0.join(BRIDGE), case.0.join("outside.lite")).unwrap();
    rename::stale(&case, token(&plan["plan_id"]));
    case.write(BRIDGE, BROKEN);
    case.write(A, &ALPHA.replace("Run();", "Run()"));
    case.offline(&[FIX, &["--apply", "--json"]].concat(), &[2]);
    case.expect("outside.lite", BROKEN);
}

#[cfg(any(unix, windows))]
#[test]
fn a19_directory_link_cannot_redirect_fix_outside_source_root() {
    let case = Case::project();
    case.write(BRIDGE, BROKEN);
    fs::rename(case.0.join("src/bridge"), case.0.join("outside")).unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(case.0.join("outside"), case.0.join("src/bridge")).unwrap();
    // A directory junction needs no Windows developer-mode symlink privilege.
    #[cfg(windows)]
    {
        let out = Command::new("cmd.exe")
            .current_dir(&case.0)
            .args(["/d", "/c", "mklink", "/J", r"src\bridge", "outside"])
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
    }
    case.offline(&[FIX, &["--apply", "--json"]].concat(), &[1, 2]);
    case.expect("outside/run.lite", BROKEN);
}
