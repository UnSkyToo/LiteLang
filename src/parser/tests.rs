use super::*;

fn expression(source: &str) -> Expr {
    let mut parser = Parser::new(source).unwrap();
    let expr = parser.expression(0).unwrap();
    assert_eq!(parser.current.text, "");
    assert_eq!(expr.span, Span::new(0, source.len()));
    expr
}

fn bad(source: &str) -> Diagnostic {
    let error = parse(source).unwrap_err().remove(0);
    let span = error.primary;
    assert!(source.get(span.start..span.end).is_some(), "{error:?}");
    assert!(error.code.starts_with("E00"));
    error
}

#[test]
fn declarations_and_shared_control_flow() {
    let source = r#"mutable type Node {
        mut Shared<Node>? Next;
        int Id;
    }
    mutable type Counter {
        mut int Id;
        mut void Set(mut Counter n, move StringBuilder b, bool ready) {
            var node = shared Node(null, this.Id);
            node.Next = node;
            if (let next = node.Next) { print($"{next.Id}"); }
            else if (ready) { { return; } } else { while (!ready) { n.Id -= 1; } }
        }
    }"#;
    let program = parse(source).unwrap();
    let node = &program.types[0];
    assert!(node.mutable && node.fields[0].mutable);
    let field = &node.fields[0].ty;
    assert_eq!(field.ty, Ty::Shared("Node".into(), true));
    assert_eq!(&source[field.span.start..field.span.end], "Shared<Node>?");
    let method = &program.types[1].methods[0];
    assert!(method.mutable);
    assert_eq!(
        method.params.iter().map(|p| p.mode).collect::<Vec<_>>(),
        [Mode::Mut, Mode::Move, Mode::Read]
    );
    let StmtKind::Bind {
        init,
        mutable: true,
        ..
    } = &method.body[0].kind
    else {
        panic!()
    };
    assert!(matches!(&init.kind, ExprKind::Shared(n, a)
        if n.text == "Node" && matches!(a[0].expr.kind, ExprKind::Null)));
    assert!(matches!(
        method.body[1].kind,
        StmtKind::Assign {
            op: AssignOp::Set,
            ..
        }
    ));
    let StmtKind::If {
        binding: Some(name),
        else_block,
        ..
    } = &method.body[2].kind
    else {
        panic!()
    };
    assert_eq!(name.text, "next");
    let StmtKind::If {
        binding: None,
        then_block,
        else_block,
        ..
    } = &else_block[0].kind
    else {
        panic!()
    };
    assert!(matches!(then_block[0].kind, StmtKind::Block(_)));
    assert!(matches!(else_block[0].kind, StmtKind::While { .. }));
}

#[test]
fn argument_spans_use_original_bytes() {
    let source = "\u{feff}// 注释\r\nvoid F() {\r\n    Go(\"阿青👩‍💻\", mut p, move b); // 末尾\r\n}";
    let program = parse(source).unwrap();
    let f = &program.functions[0];
    assert_eq!(
        f.span,
        Span::new(source.find("void").unwrap(), source.len())
    );
    let stmt = &f.body[0];
    assert_eq!(
        &source[stmt.span.start..stmt.span.end],
        "Go(\"阿青👩‍💻\", mut p, move b);"
    );
    let StmtKind::Expr(call) = &stmt.kind else {
        panic!()
    };
    let ExprKind::Call(_, args) = &call.kind else {
        panic!()
    };
    assert_eq!(call.span.end, stmt.span.end - 1);
    for (arg, mode, text, name) in [
        (&args[1], Mode::Mut, "mut p", "p"),
        (&args[2], Mode::Move, "move b", "b"),
    ] {
        assert_eq!(arg.mode, mode);
        assert_eq!(&source[arg.span.start..arg.span.end], text);
        assert_eq!(&source[arg.expr.span.start..arg.expr.span.end], name);
    }
}

#[test]
fn precedence_and_associativity() {
    fn split(expr: &Expr, expected: BinOp) -> (&Expr, &Expr) {
        let ExprKind::Binary(op, left, right) = &expr.kind else {
            panic!("{expr:?}")
        };
        assert_eq!(*op, expected);
        (left, right)
    }
    let root = expression("true || !ok && -p.F(1).X - 2 - 3 * 4 <= 5 == false");
    let (_, and) = split(&root, BinOp::Or);
    let (not, eq) = split(and, BinOp::And);
    assert!(matches!(not.kind, ExprKind::Unary(UnOp::Not, _)));
    let (le, _) = split(eq, BinOp::Eq);
    let (sub, _) = split(le, BinOp::Le);
    let (first, mul) = split(sub, BinOp::Sub);
    split(mul, BinOp::Mul);
    let (neg, _) = split(first, BinOp::Sub);
    assert!(
        matches!(&neg.kind, ExprKind::Unary(UnOp::Neg, e) if matches!(e.kind, ExprKind::Member(..)))
    );
    assert!(
        matches!(expression("-2147483648").kind, ExprKind::Unary(UnOp::Neg, e)
        if matches!(e.kind, ExprKind::Int(2147483648)))
    );
}

#[test]
fn interpolations_nest_and_keep_raw_spans() {
    let source = r#"$"中\n{{{(p with { X = F("}"), Y = 1 + 2 }).X}}} // {$"值{3}"}""#;
    let ExprKind::Interpolate(parts) = expression(source).kind else {
        panic!()
    };
    assert_eq!(parts.len(), 4);
    assert!(matches!(&parts[0].kind, ExprKind::String(s) if s == "中\n{"));
    assert_eq!(&source[parts[0].span.start..parts[0].span.end], r"中\n{{");
    let ExprKind::Member(base, _) = &parts[1].kind else {
        panic!()
    };
    assert!(matches!(&base.kind, ExprKind::With(_, fields) if fields.len() == 2));
    assert!(matches!(&parts[2].kind, ExprKind::String(s) if s == "} // "));
    assert!(matches!(&parts[3].kind, ExprKind::Interpolate(nested)
        if matches!(nested[1].kind, ExprKind::Int(3))));
    assert!(
        matches!(expression(r#""\t\r\n\\\"\0\u4E2D\u{1f600}""#).kind,
        ExprKind::String(s) if s == "\t\r\n\\\"\0中😀")
    );
}

#[test]
fn ambiguous_index_has_two_distinct_suggestions() {
    let source = "\u{feff}int Main() {\r\n let s = \"中\"; return s[i]; }";
    let error = bad(source);
    assert_eq!(error.code, "E0008");
    assert_eq!(&source[error.primary.start..error.primary.end], "[");
    assert!(error.suggestions[0].1.contains("ByteLength"));
    assert!(error.suggestions[1].1.contains("RuneCount()"));
    assert!(matches!(expression("s.Length").kind, ExprKind::Member(..)));
}

#[test]
fn malformed_input_fails_at_a_utf8_boundary() {
    for fragment in [
        "let 名 = 1;",
        "let 2p = 1;",
        "var p;",
        "if (let = n) {}",
        "x = y = 1;",
        "f(mut);",
        "p with { X = };",
        "let x = 99999999999999999999999;",
        "// eof",
    ] {
        bad(&format!("void F() {{ {fragment} }}"));
    }
    let source = "void F() { let 💡 = 1; }";
    let span = bad(source).primary;
    assert_eq!(&source[span.start..span.end], "💡");
}

#[test]
fn invalid_strings_point_to_the_delimiter_or_escape() {
    for (literal, code, offending) in [
        (r#""中\q""#, "E0004", r"\q"),
        (r#""\uD800""#, "E0004", r"\uD800"),
        (r#""\u{110000}""#, "E0004", r"\u{110000}"),
        (r#"$"{}""#, "E0005", "}"),
        (r#"$"{p""#, "E0003", "\""),
        (r#"$"a}""#, "E0003", "}"),
        ("\"跨\n行\"", "E0002", "\""),
        ("\"未结束", "E0002", "\""),
    ] {
        let source = format!("void F() {{ let s = {literal}; }}");
        let error = bad(&source);
        assert_eq!(error.code, code);
        assert_eq!(&source[error.primary.start..error.primary.end], offending);
    }
    assert_eq!(bad("void F() { \"\\").code, "E0004");
}

#[test]
fn bounds_recursion_and_iterative_chains() {
    for (prefix, unit) in [
        ("", "{"),
        ("", "if(true){}else "),
        ("", "!("),
        ("", "f("),
        ("", "$\"{"),
        ("", "p with {X="),
        ("a", ".b"),
        ("f", "()"),
        ("1", "+1"),
    ] {
        let input = format!("void F() {{ {prefix}{}", unit.repeat(20_000));
        assert_eq!(bad(&input).code, "E0006", "{unit}");
    }
    let wide = format!("void F() {{ f({}1); }}", "1,".repeat(1_000));
    parse(&wide).unwrap();
}
