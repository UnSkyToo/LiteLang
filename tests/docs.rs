//! Keep the public examples and diagnostic coordinates executable.
use serde_json::Value;

fn blocks<'a>(doc: &'a str, language: &str) -> Vec<&'a str> {
    doc.split(&format!("```{language}\n"))
        .skip(1)
        .map(|rest| rest.split_once("```").unwrap().0)
        .collect()
}

#[test]
fn lookup_example_and_selfhost_manifest_match_the_documented_bytes() {
    let doc = include_str!("../docs/design/v0.4.0/README.md");
    let example = blocks(doc, "csharp")[0];
    assert_eq!(example, include_str!("v04_language/lookup.lite"));
    lite::check(example, true).unwrap();
    let layout = include_str!("../docs/design/v0.4.0/modules.md");
    // The v0.4.0 manual describes the frozen three-target project byte for byte.
    assert_eq!(
        blocks(layout, "toml")[0],
        include_str!("fixtures/v04/selfhost/lite.toml")
    );
    assert_eq!(
        format!(
            "{}checker = \"cmd.checker\"\nnative = \"cmd.native\"\nlite = \"cmd.lite\"\n",
            blocks(layout, "toml")[0]
        ),
        include_str!("../selfhost/lite.toml")
    );
}

#[test]
fn native_boundary_and_move_witnesses_match_the_documented_bytes() {
    let doc = include_str!("../docs/design/v0.6.0/README.md");
    let example = blocks(doc, "csharp")[0];
    assert_eq!(example.len(), 591);
    assert_eq!(example, include_str!("v06/diff/boundary.lite"));
    lite::check(example, true).unwrap();
    lite::check(&example.replace("n > 0", "n >= 0"), true).unwrap();
    let moved = example.replace("return values[0];", "return b.Count;");
    let errors = lite::check(&moved, true).unwrap_err();
    let diagnostic = errors.iter().find(|d| d.code == "E0205").unwrap();
    assert_eq!(
        (diagnostic.primary.start, diagnostic.primary.end),
        (390, 391)
    );
    assert!(
        diagnostic
            .related
            .iter()
            .any(|(s, _)| (s.start, s.end) == (334, 335))
    );
}

const BATCH: &str = include_str!("../examples/batch.lite");

#[test]
fn batch_example_preserves_lf_bytes_and_borrow_diagnostics() {
    for doc in [
        include_str!("../README.md"),
        include_str!("../docs/design/v0.5.0/README.md"),
    ] {
        assert_eq!(blocks(doc, "csharp")[0], BATCH);
    }
    assert_eq!(BATCH, include_str!("fixtures/v04/controls/sample.lite"));
    assert_eq!(BATCH, include_str!("checker/hand/batch/main.lite"));
    assert_eq!(BATCH.len(), 674);
    assert!(!BATCH.contains('\r') && BATCH.ends_with("}\n"));
    lite::check(BATCH, true).unwrap();
    lite::check(&BATCH.replace("x >= limit", "x > limit"), true).unwrap();

    for (source, code, usage, binding) in [
        (BATCH.replace("var total", "let total"), "E0201", 615, 574),
        (BATCH.replace("[limit] ", ""), "E1702", 634, 518),
    ] {
        let errors = lite::check(&source, true).unwrap_err();
        let error = &errors[0];
        assert_eq!(error.code, code);
        assert_eq!((error.primary.start, error.primary.end), (usage, usage + 5));
        assert!(
            error
                .related
                .iter()
                .any(|(span, _)| (span.start, span.end) == (binding, binding + 5))
        );
    }

    let wrong_sink = BATCH
        .replace("Total : Sink<int>", "Total : Sink<string>")
        .replace("Report(int item)", "Report(string item)")
        .replace("this.Sum += item", "this.Sum += 1");
    let errors = lite::check(&wrong_sink, true).unwrap_err();
    assert_eq!(errors[0].code, "E1502");
    assert_eq!(errors[0].expected_type.as_deref(), Some("Sink<int>"));
    assert_eq!(errors[0].actual_type.as_deref(), Some("Sink<string>"));
}

#[test]
fn readme_and_offline_guide_select_the_same_calls_and_captures() {
    let query = |command: &str| {
        for doc in [
            include_str!("../README.md"),
            include_str!("../tools/USAGE.md"),
        ] {
            assert!(
                blocks(doc, "powershell")
                    .iter()
                    .any(|s| s.contains(command)),
                "{command}"
            );
        }
        let output = std::process::Command::new(env!("CARGO_BIN_EXE_lite"))
            .args(command.split_ascii_whitespace())
            .output()
            .unwrap();
        assert!(output.status.success(), "{command}: {output:?}");
        serde_json::from_slice::<Value>(&output.stdout).unwrap()
    };
    let typed = query("type examples/batch.lite --span 596..648 --why --max-bytes 4096 --json");
    assert_eq!(typed["version"], 2);
    assert_eq!(typed["result"]["selected"]["start"], 596);
    assert_eq!(typed["result"]["selected"]["end"], 648);
    let call = &typed["result"]["call"];
    assert_eq!(call["member"], "Batch<int>.ReportTo");
    assert_eq!(call["owner_type_arguments"][0], "int");
    assert_eq!(call["method_type_arguments"][0], "Total");
    let owned = query("ownership examples/batch.lite --offset 615 --json");
    assert_eq!(owned["result"]["ownership"]["argument_mode"], "mut");
    assert_eq!(owned["result"]["captures"][0]["mode"], "read");
    assert_eq!(owned["result"]["captures"][0]["name"], "limit");
    let plan = query("rename examples/batch.lite --offset 518 --to minimum --json");
    assert_eq!(plan["applied"], false);
    let edits = plan["changeset"]["files"][0]["edits"].as_array().unwrap();
    assert_eq!(edits.len(), 3);
    for (edit, start) in edits.iter().zip([518, 623, 642]) {
        assert_eq!(edit["start"], start);
        assert_eq!(edit["end"], start + 5);
        assert_eq!(edit["replacement"], "minimum");
    }
    let def = query(
        "definition --project selfhost/lite.toml --target lexer --file src/cmd/lexer/main.lite --offset 4479 --json",
    );
    assert_eq!(def["symbol"]["qualified"], "syntax.scanner.Next");
    assert_eq!(def["use"]["role"], "call");
}

#[test]
fn documented_programs_match_the_files_used_for_native_tests() {
    let programs = blocks(include_str!("../docs/design/v0.1.0/README.md"), "csharp");
    let builder = blocks(include_str!("../docs/design/v0.1.0/language.md"), "csharp")
        .into_iter()
        .find(|s| s.starts_with("string Finish"))
        .unwrap();
    for (doc, file) in [
        (programs[0], include_str!("../examples/player.lite")),
        (programs[1], include_str!("../examples/cycle.lite")),
        (builder, include_str!("../examples/builder.lite")),
    ] {
        assert_eq!(doc, file);
        lite::check(doc, false).unwrap();
    }
}

#[test]
fn readonly_example_is_the_actual_version_one_diagnostic() {
    let document = include_str!("../docs/design/v0.1.0/compiler.md");
    let expected: Value = serde_json::from_str(blocks(document, "json")[0]).unwrap();
    let source = include_str!("../examples/player.lite").replace("var player", "let player");
    let errors = lite::check(&source, true).err().unwrap();
    assert_eq!(lite::report::errors("player.lite", &errors), expected);
}

#[test]
fn module_examples_match_the_two_file_native_fixture() {
    let examples = blocks(include_str!("../docs/design/v0.2.0/README.md"), "csharp");
    for (index, file) in [
        include_str!("v02/duo/scanner.lite"),
        include_str!("v02/duo/main.lite"),
    ]
    .iter()
    .enumerate()
    {
        let (_, body) = examples[index].split_once('\n').unwrap();
        assert_eq!(body, *file);
    }
}

#[test]
fn digit_example_distinguishes_an_unhandled_call_from_an_incomplete_match() {
    let example = blocks(include_str!("../docs/design/v0.2.0/language.md"), "csharp")[0];
    lite::check(example, true).unwrap();
    let missing = example.replace("DigitError.Invalid(_) => 2", "");
    let errors = lite::check(&missing, true).unwrap_err();
    assert_eq!(errors[0].code, "E0701");
    assert_eq!(errors[0].missing_variants, ["Invalid"]);
    let unhandled = example.replace("FirstDigit(text)?", "FirstDigit(text)");
    let errors = lite::check(&unhandled, true).unwrap_err();
    assert_eq!(errors[0].code, "E0801");
    assert_eq!(
        errors[0].callee_signature.as_deref(),
        Some("int FirstDigit(string text) throws DigitError")
    );
}
