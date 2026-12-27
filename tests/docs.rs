//! Keep the public examples and diagnostic coordinates executable.
use serde_json::Value;

fn blocks<'a>(doc: &'a str, language: &str) -> Vec<&'a str> {
    doc.split(&format!("```{language}\n"))
        .skip(1)
        .map(|rest| rest.split_once("```").unwrap().0)
        .collect()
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
