use lite::{CheckedProgram, check_sources, codegen, project::Provider};

struct Fixtures;

impl Provider for Fixtures {
    fn sibling(&self, name: &str) -> std::io::Result<Vec<u8>> {
        match name {
            "left" => Ok(include_bytes!("v06/debug/left.lite").to_vec()),
            "right" => Ok(include_bytes!("v06/debug/right.lite").to_vec()),
            _ => Err(std::io::ErrorKind::NotFound.into()),
        }
    }
}

fn checked() -> CheckedProgram {
    let text = include_str!("v06/debug/main.lite")
        .replace("\r\n", "\n")
        .replace('\n', "\r\n");
    check_sources("中文𐐀.lite", text.as_bytes(), &Fixtures, false, true).unwrap()
}

fn emit(program: &CheckedProgram, lines: bool) -> String {
    let plan = &program.native;
    codegen::emit_project_with_lines(
        &plan.program,
        &plan.facts,
        &plan.reachable,
        &program.sources,
        false,
        !program.deps.io("Main").is_empty(),
        lines,
    )
    .unwrap()
}

fn metadata<'a>(ir: &'a str, instruction: &str, key: &str) -> &'a str {
    let index = instruction
        .split_once(key)
        .unwrap()
        .1
        .split(',')
        .next()
        .unwrap();
    let prefix = format!("{index} = ");
    ir.lines()
        .find_map(|line| line.strip_prefix(&prefix))
        .unwrap()
}

#[test]
fn trap_sites_survive_without_symbols_and_legacy_keeps_the_old_abi() {
    let program = checked();
    let plain = emit(&program, false);
    let lines = emit(&program, true);
    assert!(!plain.contains("!dbg") && !plain.contains("!DIFile"));
    for call in [
        "panic_site",
        "byte_at_site",
        "char_at_site",
        "view_range_site",
        "list_at",
        "list_range",
    ] {
        for ir in [&plain, &lines] {
            assert!(
                ir.lines()
                    .any(|l| l.contains(&format!("@lite_{call}(")) && l.contains("ptr @site.")),
                "{call}"
            );
        }
    }
    let sites = |ir: &str| {
        ir.lines()
            .filter(|l| l.starts_with("@site."))
            .collect::<Vec<_>>()
            .join("\n")
    };
    assert_eq!(sites(&plain), sites(&lines));
    assert!(plain.contains(
        "@site.0.176 = private constant { ptr, i32, i32 } { ptr @file.0, i32 9, i32 22 }"
    ));

    let p = &program.native;
    let legacy = codegen::emit_project(
        &p.program,
        &p.facts,
        &p.reachable,
        &program.sources,
        false,
        true,
    )
    .unwrap();
    assert!(legacy.contains("call void @lite_panic(i32 9, i32 22, i32 1)"));
    assert!(!legacy.contains("panic_site") && !legacy.contains("!dbg"));
}

#[test]
fn unicode_crlf_nested_arguments_and_distinct_scopes() {
    let program = checked();
    let ir = emit(&program, true);
    assert_eq!(ir, emit(&program, true));
    assert!(ir.contains(r#"!DIFile(filename: "\E4\B8\AD\E6\96\87\F0\90\90\80.lite""#));
    assert!(ir.contains(r#"!"CodeView", i32 1"#));
    assert!(ir.contains("emissionKind: LineTablesOnly"));
    let source = &program.sources.files[0].text;
    let expected = "2147483647 + n";
    assert_eq!(&source[176..190], expected);
    let trap = ir
        .lines()
        .find(|l| l.contains("call void @lite_panic_site(ptr @site.0.176,"))
        .unwrap();
    assert!(metadata(&ir, trap, "!dbg ").starts_with("!DILocation(line: 9, column: 22,"));
    assert_eq!(metadata(&ir, trap, "!lite.span "), "!{i64 176, i64 190}");
    for (module, col) in [("left", 24), ("right", 13)] {
        let symbol = format!("F.{module}$Step");
        let call = ir
            .lines()
            .find(|l| l.contains(&format!("call i32 @{symbol}(")))
            .unwrap();
        assert!(
            metadata(&ir, call, "!dbg ")
                .starts_with(&format!("!DILocation(line: 36, column: {col},"))
        );
        let def = ir
            .lines()
            .find(|l| l.starts_with(&format!("define internal i32 @{symbol}(")))
            .unwrap();
        let scope = metadata(&ir, def.trim_end_matches(" {"), "!dbg ");
        assert!(scope.contains(&format!("linkageName: \"{symbol}\"")));
        assert!(metadata(&ir, scope, "file: ").contains(&format!("filename: \"{module}.lite\"")));
    }
}

#[test]
fn match_switch_is_one_instruction_and_specializations_do_not_alias() {
    let input = r#"enum Pick { A, B }
T Id<T>(T value) { return value; }
int Main() {
    let x = Id<int>(42);
    let y = Id<string>("abc");
    return match (Pick.A) { Pick.A => x, Pick.B => y.ByteLength };
}"#;
    let ir = emit(&lite::check(input, false).unwrap(), true);
    let switch = ir
        .split_once("switch i32 ")
        .unwrap()
        .1
        .split_once(']')
        .unwrap();
    assert!(!switch.0.contains("!dbg"));
    assert!(switch.1.starts_with(", !dbg !"));
    assert_eq!(
        ir.matches(r#"distinct !DISubprogram(name: "F.Id$F"#)
            .count(),
        2
    );
}

#[test]
fn entry_return_retains_a_line_when_the_call_folds_to_a_constant() {
    let ir = emit(
        &lite::check(include_str!("../examples/add.lite"), true).unwrap(),
        true,
    );
    let ret = ir
        .lines()
        .find(|line| line.starts_with("  ret i32 %result,"))
        .unwrap();
    let location = metadata(&ir, ret, "!dbg ");
    assert!(location.starts_with("!DILocation(line: 2, column: 5,"));
    assert!(metadata(&ir, location.trim_end_matches(')'), "scope: ").contains("name: \"main\""));
}

#[test]
fn large_column_is_unknown_in_llvm_but_preserved_in_the_runtime() {
    let input = format!(
        "int Main(List<string> args) {{\n{}return args.Count + 1;\n}}",
        " ".repeat(65535)
    );
    let ir = emit(&lite::check(&input, true).unwrap(), true);
    assert!(ir.contains("i32 2, i32 65543 }"));
    assert!(ir.contains("!DILocation(line: 2, column: 0,"));
}
