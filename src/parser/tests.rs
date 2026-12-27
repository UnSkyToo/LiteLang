use super::*;

fn expression(source: &str) -> Expr {
    let mut parser = Parser::new(source, 0).unwrap();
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

#[test]
fn module_paths_and_spans_survive_parsing() {
    let source = concat!(
        "\u{feff}// 中\r\nimport std.io;\r\nimport scanner;\r\n",
        "pub enum Error { Input(io.InputError), End, }\n",
        "pub mutable type Reader {\n",
        "    mut Shared<scanner.Node>? Head;\n",
        "    mut scanner.Token Read(StringView s, byte b, char c) throws io.InputError {\n",
        "        let node = shared scanner.Node(null);\n",
        "        throw io.InputError.IoError(1);\n",
        "    }\n",
        "}\n",
        "void RawWrite(string text) throws io.OutputError;\n",
        "pub void Write() {}\n"
    );
    let p = parse_file(source, 7).unwrap();
    let raw = |span: Span| {
        assert_eq!(span.file, 7);
        &source[span.start..span.end]
    };
    assert_eq!(p.imports[0].text, "std.io");
    assert_eq!(raw(p.imports[0].span), "std.io");
    assert_eq!(raw(p.imports[1].span), "scanner");
    assert!(!p.allow_library);
    let e = &p.enums[0];
    assert!(e.public);
    assert_eq!(raw(e.span), "pub enum Error { Input(io.InputError), End, }");
    assert_eq!(raw(e.variants[0].name.span), "Input");
    let ty = e.variants[0].payload.as_ref().unwrap();
    assert_eq!(raw(ty.span), "io.InputError");
    assert_eq!(ty.ty, Ty::Named("io.InputError".into()));
    assert!(e.variants[1].payload.is_none());
    let reader = &p.types[0];
    assert!(reader.public && reader.mutable);
    assert!(raw(reader.span).starts_with("pub mutable type Reader"));
    assert_eq!(
        reader.fields[0].ty.ty,
        Ty::Shared("scanner.Node".into(), true)
    );
    assert_eq!(raw(reader.fields[0].ty.span), "Shared<scanner.Node>?");
    let method = &reader.methods[0];
    assert!(method.mutable && !method.external);
    assert_eq!(method.ret.ty, Ty::Named("scanner.Token".into()));
    assert_eq!(raw(method.throws.as_ref().unwrap().span), "io.InputError");
    assert_eq!(
        method.params.iter().map(|p| &p.ty.ty).collect::<Vec<_>>(),
        [&Ty::View, &Ty::Byte, &Ty::Char]
    );
    assert!(matches!(&method.body[0].kind, StmtKind::Bind { init, .. }
        if matches!(&init.kind, ExprKind::Shared(name, _) if name.text == "scanner.Node" && raw(name.span) == "scanner.Node")));
    let StmtKind::Throw(expr) = &method.body[1].kind else {
        panic!()
    };
    assert_eq!(raw(expr.span), "io.InputError.IoError(1)");
    assert!(matches!(&expr.kind, ExprKind::Call(member, _)
        if matches!(&member.kind, ExprKind::Member(inner, _) if matches!(inner.kind, ExprKind::Member(..)))));
    let raw_write = &p.functions[0];
    assert!(raw_write.external && !raw_write.public && raw_write.body.is_empty());
    assert!(raw(raw_write.span).ends_with("io.OutputError;"));
    assert!(p.functions[1].public && !p.functions[1].external);
}

#[test]
fn match_forms_and_propagation_keep_distinct_nodes() {
    let source = r#"void Scan() throws scanner.Diagnostic {
        match (scanner.Next()?) {
            scanner.Step.Found(token) => { Print(token); }
            scanner.Step.End(_) => {}
        }
        let n = match (Read()) {
            Ok(n) => { yield n + io.Get()?(scanner.Diagnostic.Input).Value; },
            Err(_) => b'\xFF',
        };
    }"#;
    let p = parse_file(source, 13).unwrap();
    let raw = |span: Span| {
        assert_eq!(span.file, 13);
        &source[span.start..span.end]
    };
    let stmts = &p.functions[0].body;
    let StmtKind::Match(subject, arms) = &stmts[0].kind else {
        panic!()
    };
    assert!(
        matches!(&subject.kind, ExprKind::Try(call, None) if raw(call.span) == "scanner.Next()")
    );
    assert_eq!(raw(subject.span), "scanner.Next()?");
    assert_eq!(arms[0].pattern.text, "scanner.Step.Found");
    assert_eq!(raw(arms[0].pattern.span), "scanner.Step.Found");
    assert_eq!(raw(arms[0].binding.as_ref().unwrap().span), "token");
    assert_eq!(raw(arms[1].span), "scanner.Step.End(_) => {}");
    assert_eq!(arms[1].binding.as_ref().unwrap().text, "_");
    assert!(arms[1].body.is_empty());
    let StmtKind::Bind { init, .. } = &stmts[1].kind else {
        panic!()
    };
    let ExprKind::Match(subject, arms) = &init.kind else {
        panic!()
    };
    assert!(matches!(subject.kind, ExprKind::Call(..)));
    assert!(matches!(arms[1].body.kind, ExprKind::Byte(255)));
    assert_eq!(raw(arms[1].span), r"Err(_) => b'\xFF'");
    let ExprKind::Block(body) = &arms[0].body.kind else {
        panic!()
    };
    let StmtKind::Yield(expr) = &body[0].kind else {
        panic!()
    };
    let ExprKind::Binary(BinOp::Add, _, rhs) = &expr.kind else {
        panic!()
    };
    let ExprKind::Member(base, _) = &rhs.kind else {
        panic!()
    };
    let ExprKind::Try(call, Some(mapping)) = &base.kind else {
        panic!()
    };
    assert_eq!(raw(call.span), "io.Get()");
    assert_eq!(mapping.text, "scanner.Diagnostic.Input");
    assert_eq!(raw(mapping.span), mapping.text);
    assert_eq!(raw(base.span), "io.Get()?(scanner.Diagnostic.Input)");
}

#[test]
fn literals_cover_byte_range_and_unicode_scalars() {
    for b in 0..=255u8 {
        assert!(matches!(expression(&format!(r"b'\x{b:02X}'")).kind, ExprKind::Byte(n) if n == b));
    }
    for (src, c) in [
        ("'💡'", '💡'),
        (r"'\u{1F4A1}'", '💡'),
        (r"'\u4E2D'", '中'),
        (r"'\u{10FFFF}'", '\u{10ffff}'),
        (r"'\''", '\''),
        (r"'\\'", '\\'),
        (r"'\0'", '\0'),
        (r"'\n'", '\n'),
        (r"'\r'", '\r'),
        (r"'\t'", '\t'),
    ] {
        assert!(matches!(expression(src).kind, ExprKind::Char(value) if value == c));
    }
    for (src, code, at) in [
        ("''", "E0009", "''"),
        ("'👩‍💻'", "E0009", "'👩‍💻'"),
        ("b'ab'", "E0009", "b'ab'"),
        ("'a\r\n", "E0009", "'a"),
        ("b'a", "E0009", "b'a"),
        ("b'💡'", "E0010", "💡"),
        ("b'\t'", "E0010", "\t"),
        (r"b'\x4G'", "E0004", r"\x4"),
        (r"b'\x'", "E0004", r"\x"),
        (r"b'\u0041'", "E0004", r"\u"),
        (r"'\x41'", "E0004", r"\x"),
        (r"'\uD800'", "E0004", r"\uD800"),
        (r"'\u{110000}'", "E0004", r"\u{110000}"),
        (r"'\u{1234567}'", "E0004", r"\u{123456"),
        (r#"$"{x"#, "E0003", "{"),
        (r#"$"{x + "#, "E0003", "{"),
    ] {
        let source = format!("// 中\r\nvoid F() {{ let x = {src}");
        let error = parse_file(&source, 9).unwrap_err().remove(0);
        assert_eq!(error.code, code, "{src}");
        let start = source.rfind(at).unwrap();
        assert_eq!(error.primary, Span::at(9, start, start + at.len()), "{src}");
    }
}

#[test]
fn malformed_v02_syntax_is_rejected_before_resolution() {
    for src in [
        "type T {} import a;",
        "pub import std.io;",
        "enum K {}",
        "enum K { A(), B }",
        "enum K { A(int, int) }",
        "type T { void F(); }",
        "type T { pub int Field; }",
        "void F() { match (x) {} }",
        "void F() { match (x) { A => 1 } }",
        "void F() { match (x) { A => {}, B => {} } }",
        "void F() { return match (x) { A => 1 B => 2 }; }",
        "void F() { return match (x) { A(a, b) => 1 }; }",
        "void F() { let x = { 1 }; }",
        "void F() { let x = a?; }",
        "void F() { F()??; }",
        "void F() { F()?(); }",
        "void F() { F()?E.Bad; }",
    ] {
        assert!(parse(src).is_err(), "{src}");
    }
    for keyword in ["import", "pub", "enum", "match", "yield", "throws", "throw"] {
        let source = format!("void F() {{ let {keyword} = 1; }}");
        let error = bad(&source);
        assert_eq!(&source[error.primary.start..error.primary.end], keyword);
        assert_eq!(error.suggestions[0].0, "rename");
    }
    for separator in [",", " throws"] {
        let source = format!("void F() throws io.InputError{separator} io.OutputError {{}}");
        let error = parse_file(&source, 4).unwrap_err().remove(0);
        assert_eq!(error.code, "E0802");
        assert_eq!(error.related[0].0, Span::at(4, 16, 29));
        assert_eq!(error.primary.file, 4);
        assert_eq!(
            &source[error.primary.start..error.primary.end],
            "io.OutputError"
        );
    }
    let errors = parse("int F() { return { yield; }; }").unwrap_err();
    assert_eq!(errors[0].code, "E0704");
}

#[test]
fn nested_blocks_and_matches_obey_the_tree_limit() {
    for part in ["{ yield ", "match (x) { A => "] {
        let source = format!("void F() {{ return {}", part.repeat(1_000));
        assert_eq!(bad(&source).code, "E0006");
    }
    let source = format!("void F() {{ {}", "match (x) { A => {".repeat(1_000));
    assert_eq!(bad(&source).code, "E0006");
    let source = format!(
        "void F() {{ return {{ yield x{}; }}{}; }}",
        ".a".repeat(32),
        ".b".repeat(32)
    );
    assert_eq!(bad(&source).code, "E0006");
}
