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
    assert_eq!(
        blocks(layout, "toml")[0],
        include_str!("../selfhost/lite.toml")
    );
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
