use super::*;

pub(super) const ENUMS: &str = include_str!("enums.lite");
pub(super) const BLOCKS: &str = include_str!("blocks.lite");
pub(super) const ERRORS: &str = include_str!("errors.lite");
pub(super) const EXITS: &str = include_str!("exits.lite");

#[test]
fn a03_a05_resource_programs_are_valid_without_gc() {
    for program in [ENUMS, BLOCKS, ERRORS, EXITS] {
        let case = Case::new("main", program);
        assert_eq!(case.check(true, 0)["requires_gc"], false);
    }
}

#[test]
fn a03_both_missing_matches_identify_the_new_declaration() {
    let tokens = "pub enum Kind { Word, Symbol, Arrow }";
    let source = r#"import tokens;
        void Visit(tokens.Kind k) {
            match (k) { tokens.Kind.Word => {} tokens.Kind.Symbol => {} }
        }
        int Number(tokens.Kind k) {
            return match (k) { tokens.Kind.Word => 1, tokens.Kind.Symbol => 2 };
        }
        int Main() {
            if (tokens.Kind.Word == tokens.Kind.Symbol) { return 1; }
            return 0;
        }
    "#;
    let case = Case::new("main", source);
    case.module("tokens.lite", tokens);
    let result = case.check(true, 1);
    let errors = result["diagnostics"].as_array().unwrap();
    assert_eq!(errors.len(), 2, "{result}");
    for (d, (at, _)) in errors.iter().zip(source.match_indices("match (k)")) {
        assert_eq!(d["code"], "E0701");
        assert_eq!(d["missing_variants"], json!(["Arrow"]));
        assert_eq!(d["primary"]["file"], "main.lite");
        assert_eq!(d["primary"]["start"], at);
        related(d, "tokens.lite", tokens, "Arrow");
    }
    assert_eq!(
        case.frontend("build", "main.lite", true, 1)["diagnostics"],
        result["diagnostics"]
    );
    case.module(
        "main.lite",
        &source
            .replace("Symbol => {}", "Symbol => {} tokens.Kind.Arrow => {}")
            .replace("Symbol => 2", "Symbol => 2, tokens.Kind.Arrow => 3"),
    );
    case.check(true, 0);
}

#[test]
fn a03_each_pattern_once_and_no_catch_all_even_after_full_coverage() {
    for pattern in ["K.One", "_", "default", "rest"] {
        for body in [
            format!("match (K.One) {{ K.One => {{}} K.Two(_) => {{}} {pattern} => {{}} }}"),
            format!("let n = match (K.One) {{ K.One => 1, K.Two(_) => 2, {pattern} => 3 }};"),
        ] {
            let source = format!("enum K {{ One, Two(int) }} int Main() {{ {body} return 0; }}");
            Case::new("main", &source).error("E0702");
        }
    }
    // v0.4 compares enums when every payload is comparable, even if the
    // particular variant being compared has no payload.
    Case::new(
        "main",
        "enum K { One, Two(int) } enum Other { Two(int) } int Main() { let eq = K.One == K.One; return 0; }",
    )
    .check(true, 0);
    for body in [
        "let k = K.One(1);",
        "let k = K.Two;",
        "let k = K.Two(true);",
        "let eq = K.Two(1) == Other.Two(1);",
        "match (K.One) { K.One => {} K.Two => {} }",
        "match (K.One) { K.One(x) => {} K.Two(_) => {} }",
        "match (K.One) { K.One => {} K.Two(x) => { x = 2; } }",
        "match (K.One) { K.One => {} Other.Two(_) => {} }",
    ] {
        semantic_error(&format!(
            "enum K {{ One, Two(int) }} enum Other {{ Two(int) }} int Main() {{ {body} return 0; }}"
        ));
    }
}

#[test]
fn a03_payload_layout_must_be_finite_and_immutable() {
    for decl in [
        "enum E { Again(E) }",
        "enum E { Again(T) } type T { E Next; }",
        "enum E { Again(F) } enum F { Again(E) }",
        "mutable type M { mut int X; } enum E { Item(M) }",
        "mutable type M { mut int X; } enum E { Item(Shared<M>) }",
        "enum E { Item(StringBuilder) }",
        "enum E { Item(StringView) }",
    ] {
        semantic_error(&format!("{decl} int Main() {{ return 0; }}"));
    }
}

#[test]
fn a04_blocks_require_a_target_and_a_value_on_every_normal_path() {
    for (body, code) in [
        ("yield 1;", "E0704"),
        ("let n = { if (stop) { yield 1; } };", "E0704"),
        ("let n = { return 1; };", "E0704"),
        ("let n = { if (stop) { yield true; } yield 1; };", "E0703"),
        ("let n = match (K.A) { K.A => 1, K.B => false };", "E0703"),
        (
            "let n = match (K.A) { K.A => 1, K.B => { if (stop) { yield 2; } } };",
            "E0704",
        ),
    ] {
        let source = format!(
            "enum K {{ A, B }} int F(bool stop) {{ {body} return 0; }} int Main() {{ return F(true); }}"
        );
        Case::new("main", &source).error(code);
    }
    semantic_error(r#"int Main() { let n = { yield print("no value"); }; return 0; }"#);
}

#[test]
fn a04_deep_blocks_report_a_depth_error_in_the_cli() {
    let deep = format!(
        "int Main() {{ return {}1{}; }}",
        "{ yield ".repeat(80),
        "; }".repeat(80)
    );
    Case::new("main", &deep).error("E0006");
}

#[test]
fn a04_moved_paths_are_checked_at_merges_and_loop_back_edges() {
    for stmt in [
        "match (k) { K.A => { Take(move b); } K.B => {} }",
        "let ok = match (k) { K.A => Take(move b), K.B => true };",
        "let ok = { if (test) { yield Take(move b); } yield false; };",
        "let ok = test && { yield Take(move b); };",
        "let ok = { while (test) { Take(move b); } yield false; };",
    ] {
        let source = format!(
            r#"
            enum K {{ A, B }}
            bool Take(move StringBuilder b) {{ return true; }}
            void Visit(K k, bool test) {{
                var b = StringBuilder();
                {stmt}
                b.Append("!");
            }}
            int Main() {{ Visit(K.A, false); return 0; }}
        "#
        );
        let d = Case::new("main", &source).error("E0205");
        assert!(
            !d["related"].as_array().unwrap().is_empty(),
            "{source}\n{d}"
        );
    }
}

#[test]
fn a05_no_silent_failures_or_implicit_mapping() {
    let read = "pub enum Failure { Bad } pub int Read() throws Failure { throw Failure.Bad; }";
    for (stmt, code) in [
        ("reader.Read();", "E0801"),
        ("let _ = reader.Read();", "E0801"),
        ("let n = reader.Read();", "E0801"),
        ("let n = reader.Read()?;", "E0802"),
        ("let n = reader.Read()?(Outer.Wrong);", "E0803"),
        ("let n = reader.Read()?(Other.Right);", "E0803"),
        ("let n = reader.Read()?(Outer.Missing);", "E0803"),
    ] {
        let source = format!(
            r#"
            import reader;
            enum Outer {{ Right(reader.Failure), Wrong(int) }}
            enum Other {{ Right(reader.Failure) }}
            void Try() throws Outer {{ {stmt} }}
            int Main() {{ return 0; }}
        "#
        );
        let case = Case::new("main", &source);
        case.module("reader.lite", read);
        let d = case.error(code);
        assert_eq!(d["primary"]["file"], "main.lite");
        if code == "E0801" {
            related(&d, "reader.lite", read, "Read");
        }
        if code == "E0802" {
            assert_eq!(d["actual_type"], "reader.Failure");
            assert_eq!(d["expected_type"], "Outer");
            let target = named(&d["candidates"], "Outer.Right");
            assert_eq!(span(&source, "main.lite", &target["site"]), "Right");
        }
    }
}

#[test]
fn a05_signatures_mapping_syntax_and_result_patterns() {
    let prefix = "enum E { Bad } enum F { Wrap(E) } int Read() throws E { throw E.Bad; }";
    for (declaration, code) in [
        ("void Work() throws E, F {}", "E0802"),
        ("void Work() throws E throws F {}", "E0802"),
        ("void Work() throws F { Read()?F.Wrap; }", "E0803"),
        ("void Work() throws F { Read()?(); }", "E0803"),
    ] {
        let case = Case::new(
            "main",
            &format!("{prefix} {declaration} int Main() {{ return 0; }}"),
        );
        let d = case.error(code);
        let at = d["primary"]["start"].as_u64().unwrap() as usize;
        assert!(
            (prefix.len() + 1..=prefix.len() + declaration.len()).contains(&at),
            "{d}"
        );
    }
    for decl in [
        "int Main() throws E { return 0; }",
        "int Main() { return Read()?; }",
        "int Main() { throw E.Bad; }",
        "int Fails() throws int { throw 0; } int Main() { return 0; }",
        "int Plain() { return 0; } int Main() { return Plain()?; }",
        "int Main() { return match (Read()) { Ok => 0, Err(_) => 1 }; }",
        "void Save() throws E {} int Main() { return match (Save()) { Ok(x) => 0, Err(_) => 1 }; }",
    ] {
        semantic_error(&format!("{prefix} {decl}"));
    }
    let source = format!("{prefix} int Main() {{ return match (Read()) {{ Ok(n) => n }}; }}");
    assert_eq!(
        Case::new("main", &source).error("E0701")["missing_variants"],
        json!(["Err"])
    );
}
