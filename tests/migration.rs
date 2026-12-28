//! Source compatibility checks for the v0.2 -> v0.3 parser transition.
//! Keep interpretation tests independent of name lookup and code generation.
use lite::ast::{BinOp, ExprKind, Span, StmtKind};
use lite::parser::lexer::{Lexer, TokenKind};

#[test]
fn longest_symbols_require_adjacent_bytes_and_keep_generic_closers_separate() {
    let prefix = "\u{feff}// 中文\r\n";
    let source = format!("{prefix}?. ?? .. ^ : ? . ? ? . . >> ??? ...");
    let mut lexer = Lexer::new(&source, 3);
    for (offset, text) in [
        (0, "?."),
        (3, "??"),
        (6, ".."),
        (9, "^"),
        (11, ":"),
        (13, "?"),
        (15, "."),
        (17, "?"),
        (19, "?"),
        (21, "."),
        (23, "."),
        (25, ">"),
        (26, ">"),
        (28, "??"),
        (30, "?"),
        (32, ".."),
        (34, "."),
    ] {
        let token = lexer.next_token().unwrap();
        let start = prefix.len() + offset;
        assert_eq!(token.kind, TokenKind::Symbol);
        assert_eq!(token.text, text);
        assert_eq!(token.span, Span::at(3, start, start + text.len()));
    }
    let eof = lexer.next_token().unwrap();
    assert_eq!(eof.kind, TokenKind::Eof);
    assert_eq!(eof.span, Span::at(3, source.len(), source.len()));
}

fn expression(text: &str) -> ExprKind {
    let source = format!("int Main() {{ return {text}; }}");
    let program = lite::parser::parse(&source).unwrap();
    let StmtKind::Return(Some(expr)) = &program.functions[0].body[0].kind else {
        panic!("missing return expression in {source}");
    };
    assert_eq!(&source[expr.span.start..expr.span.end], text);
    expr.kind.clone()
}

#[test]
fn generic_calls_commit_only_with_a_call_or_member_suffix() {
    // The v0.2 baseline parsed F<T>(x) as two comparisons.
    for text in ["F<T>(x)", "F < T > (x)", "F<List<int>>(x)"] {
        assert!(matches!(expression(text), ExprKind::Call(callee, args)
            if matches!(callee.kind, ExprKind::Generic(..)) && args.len() == 1));
    }
    assert!(matches!(expression("E<T>.None"), ExprKind::Member(base, _)
        if matches!(base.kind, ExprKind::Generic(..))));
    for text in ["(a < b) > (c)", "a < b > c"] {
        assert!(
            matches!(expression(text), ExprKind::Binary(BinOp::Gt, lhs, _)
            if matches!(lhs.kind, ExprKind::Binary(BinOp::Lt, ..)))
        );
    }
    assert!(matches!(
        expression("a < b"),
        ExprKind::Binary(BinOp::Lt, ..)
    ));
}

#[test]
fn propagation_optional_access_and_text_indexing_are_distinct_before_checking() {
    assert!(
        matches!(expression("Read()?.Size"), ExprKind::OptionalMember(base, _)
        if matches!(base.kind, ExprKind::Call(..)))
    );
    assert!(
        matches!(expression("(Read()?).Size"), ExprKind::Member(base, _)
        if matches!(base.kind, ExprKind::Try(_, None)))
    );
    let spaced = "int Main() { return Read()? .Size; }";
    let errors = lite::parser::parse(spaced).unwrap_err();
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert_eq!(errors[0].code, "E1102");
    let dot = spaced.find('.').unwrap();
    assert_eq!(errors[0].primary, Span::new(dot, dot + 1));
    assert!(
        matches!(expression("a ?? b ?? c"), ExprKind::Binary(BinOp::Coalesce, _, rhs)
        if matches!(rhs.kind, ExprKind::Binary(BinOp::Coalesce, ..)))
    );
    assert!(matches!(expression(r#""中"[0]"#), ExprKind::Index(..)));
    assert!(
        matches!(expression(r#""中"[..^1]"#), ExprKind::Slice(_, None, Some(end))
        if matches!(end.kind, ExprKind::FromEnd(_)))
    );
}

#[test]
fn string_subscripts_still_point_at_the_bracket_after_trivia() {
    // Moving E0008 from parsing to type checking must not lose the token site.
    for expr in ["s // 中\r\n    [0]", "s // [ in comment\r\n    [0..1]"] {
        let source = format!(r#"int Main() {{ let s = "A中👩‍💻"; return {expr}; }}"#);
        let errors = lite::check(&source, true).unwrap_err();
        assert_eq!(errors.len(), 1, "{errors:?}");
        let d = &errors[0];
        assert_eq!(d.code, "E0008");
        let bracket = source.rfind('[').unwrap();
        assert_eq!(d.primary, Span::new(bracket, bracket + 1), "{source}");
        assert!(d.suggestions[0].1.contains("ByteLength"));
        assert!(d.suggestions[1].1.contains("RuneCount"));
    }
}

#[test]
fn new_name_collisions_point_to_the_declaration_and_contextual_names_survive() {
    for (names, code, template) in [
        (
            &["unique", "foreach", "in", "break", "continue"][..],
            "E0005",
            "int Main() { let NAME = 1; return 0; }",
        ),
        (
            &["Option", "List", "ListBuilder", "ListView"][..],
            "E0101",
            "type NAME { int X; } int Main() { return 0; }",
        ),
    ] {
        for name in names {
            let source = template.replace("NAME", name);
            let errors = lite::check(&source, true).unwrap_err();
            let start = template.find("NAME").unwrap();
            assert_eq!(errors[0].code, code, "{source}\n{errors:?}");
            assert_eq!(
                errors[0].primary,
                Span::new(start, start + name.len()),
                "{source}"
            );
        }
    }
    lite::check(
        "enum Kind { Some, None, Ok, Err }
         int Main() {
             let constructor = Kind.None;
             return match (constructor) {
                 Kind.Some => 1, Kind.None => 0, Kind.Ok => 2, Kind.Err => 3
             };
         }",
        true,
    )
    .unwrap();
}

#[test]
fn recovery_preserves_named_and_discarded_initializers_without_cascades() {
    for last in ["z", "_"] {
        let source = format!(
            "\u{feff}// 中文\r\nint Main() {{ let x = ; let y = x + 2; let {last} = ; return y; }}"
        );
        let parsed = lite::parser::recover(&source, 0);
        assert!(!parsed.stopped && !parsed.truncated);
        assert_eq!(parsed.diagnostics.len(), 2, "{:?}", parsed.diagnostics);
        let body = &parsed.program.functions[0].body;
        assert_eq!(body.len(), 4, "{body:?}");
        for (index, binding) in [(0, "x"), (2, last)] {
            assert!(
                matches!(&body[index].kind, StmtKind::Bind { name, init, .. }
                if name.text == binding && matches!(init.kind, ExprKind::Error))
            );
        }
        assert!(matches!(&body[1].kind, StmtKind::Bind { name, init, .. }
            if name.text == "y" && matches!(init.kind, ExprKind::Binary(BinOp::Add, ..))));
        assert!(matches!(&body[3].kind, StmtKind::Return(Some(expr))
            if matches!(&expr.kind, ExprKind::Name(n) if n.text == "y")));

        let errors = lite::check(&source, true).unwrap_err();
        assert_eq!(errors.len(), 2, "{errors:?}");
        for diagnostics in [&parsed.diagnostics, &errors] {
            for (error, (at, _)) in diagnostics.iter().zip(source.match_indices("= ;")) {
                assert_eq!(error.code, "E0005");
                assert_eq!(error.primary, Span::new(at + 2, at + 3));
            }
        }
    }
}
