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
    // The AST now retains the index until the receiver type is known.
    let p = parse(source).unwrap();
    let StmtKind::Return(Some(expr)) = &p.functions[0].body[1].kind else {
        panic!()
    };
    let ExprKind::Index(base, index) = &expr.kind else {
        panic!()
    };
    assert_eq!(&source[base.span.end..index.span.start], "[");
    assert_eq!(&source[expr.span.start..expr.span.end], "s[i]");
    let errors = crate::check(source, true).unwrap_err();
    let error = &errors[0];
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
            Ok(n) => { yield n + (io.Get()?(scanner.Diagnostic.Input)).Value; },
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
    assert_eq!(raw(base.span), "(io.Get()?(scanner.Diagnostic.Input))");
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
    let record = parse("type T { pub int Field; }").unwrap();
    assert!(record.types[0].fields[0].public);
    assert_eq!(record.types[0].fields[0].span, Span::new(9, 23));
    for src in [
        "type T {} import a;",
        "pub import std.io;",
        "enum K {}",
        "enum K { A(), B }",
        "enum K { A(int, int) }",
        "type T { void F(); }",
        "type T { mut pub int Field; }",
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

#[test]
fn recovery_distinguishes_absence_damage_and_fatal_lookahead() {
    let source = "import ok; void F() { return; let x = ; return 1 + ; } int Next() {}💡";
    let result = recover(source, 5);
    assert!(result.stopped && !result.truncated);
    assert_eq!(result.program.imports[0].text, "ok");
    assert_eq!(result.program.functions[1].name.text, "Next");
    let body = &result.program.functions[0].body;
    assert!(matches!(body[0].kind, StmtKind::Return(None)));
    assert!(matches!(&body[1].kind, StmtKind::Bind { name, init, .. }
        if name.text == "x" && matches!(init.kind, ExprKind::Error)));
    let StmtKind::Return(Some(expr)) = &body[2].kind else {
        panic!()
    };
    let ExprKind::Binary(BinOp::Add, left, right) = &expr.kind else {
        panic!()
    };
    assert!(matches!(left.kind, ExprKind::Int(1)));
    assert!(matches!(right.kind, ExprKind::Error));
    let at = source.rfind(';').unwrap();
    assert_eq!(
        (right.span.start, right.span.end, expr.span.end),
        (at, at, at)
    );
    assert_eq!(result.diagnostics.len(), 3);
    let missing = &result.diagnostics[1];
    assert_eq!(missing.primary, Span::at(5, at, at + 1));
    assert_eq!(missing.expected, ["expression"]);
    assert_eq!(missing.found.as_deref(), Some(";"));
    assert_eq!(missing.recovery, Some("error_node"));
    assert!(missing.fixes.is_empty());
    assert_eq!(result.diagnostics[2].code, "E0001");
    assert_eq!(result.diagnostics[2].recovery, Some("stop"));
}

#[test]
fn recovery_skips_nested_quoted_punctuation_and_keeps_later_items() {
    let source = r#"import broken. ; import good;
        type Broken { List<1> Items; int Kept; }
        int F(int a,, int b) {
            ) F(";", G($"{ { yield "};"; } } // }}}}", y)); // ; }
            return $"x{F(1} // y";
        }
        int After() { return 1; }"#;
    let result = recover(source, 2);
    assert!(!result.stopped);
    let raw = |s: Span| &source[s.start..s.end];
    assert_eq!(raw(result.program.error_decls[0]), "import broken. ;");
    assert_eq!(result.program.imports[0].text, "good");
    assert_eq!(
        result.program.types[0].fields[0].ty.ty,
        Ty::List(Box::new(Ty::Error))
    );
    assert_eq!(result.program.types[0].fields[1].name.text, "Kept");
    let f = &result.program.functions[0];
    assert_eq!(f.params[1].name.text, "b");
    let gap = source.find(",,").unwrap() + 1;
    assert_eq!(f.error_params, [Span::at(2, gap, gap)]);
    assert!(matches!(f.body[0].kind, StmtKind::Error));
    assert!(raw(f.body[0].span).ends_with("y));"));
    assert!(
        matches!(&f.body[1].kind, StmtKind::Return(Some(Expr {kind:ExprKind::Interpolate(parts),..}))
        if matches!(&parts[2].kind,ExprKind::String(s) if s==" // y"))
    );
    assert_eq!(result.program.functions[1].name.text, "After");
    assert_eq!(result.diagnostics.len(), 5);
    assert!(result.diagnostics.iter().all(|d| d.fixes.is_empty()));
}

#[test]
fn only_complete_unambiguous_delimiters_get_edits() {
    let source =
        "\u{feff}// 中\r\nint Main() {\r\n let a = \"🦀\" // 1\r\n let b = 2\r\n return F(a,b; }";
    let result = recover(source, 8);
    let points = [
        (source.find(" // 1").unwrap(), ";"),
        (source.find("2\r").unwrap() + 1, ";"),
        (source.find(';').unwrap(), ")"),
    ];
    assert_eq!(result.diagnostics.len(), points.len());
    let mut fixed = source.to_owned();
    for (d, (at, text)) in result.diagnostics.iter().zip(points).rev() {
        let pos = Span::at(8, at, at);
        assert_eq!(d.inserted, Some((pos, text.to_owned())));
        assert_eq!(d.related, [(pos, "insertion".into())]);
        assert_eq!(d.fixes.len(), 1);
        assert_eq!(d.fixes[0].effects, ["insert_delimiter"]);
        assert_eq!(d.fixes[0].applicability, "automatic");
        assert_eq!(d.fixes[0].edits, [(pos, text.to_owned())]);
        fixed.insert_str(at, text);
    }
    parse(&fixed).unwrap();
    for bad in [
        "F(F(1;",
        "F(G(a,b);",
        "(F(1;",
        "F(1 2);",
        "1 + ;",
        "[1 2];",
        "[1;",
        "F(1,;",
        "F(,);",
        "F(1",
    ] {
        let result = parse(&format!("int F() {{ return {bad} }}")).unwrap_err();
        assert!(result.iter().all(|d| d.fixes.is_empty()), "{bad}");
    }
}

#[test]
fn alias_contract_and_bounds_retain_original_name_sites() {
    let source = "\u{feff}// 位置💡\r\nimport syntax . ast as tree;
        pub interface Sink { mut void Send(tree.Node item) throws Failure; }
        pub key type Wrap<T> : tree . Named, Sink where T : Key { T Value; }
        key enum Item<T> where T : Key { First(T) }
        void Use<T, borrow // S\r\n S>(T key, mut S sink) throws Failure
            where S : tree . Named, Sink where T : Key { sink.Send(key); }";
    let p = parse_file(source, 7).unwrap();
    let raw = |s: Span| {
        assert_eq!(s.file, 7);
        &source[s.start..s.end]
    };
    let import = &p.imports[0];
    assert_eq!(import.text, "syntax.ast");
    assert_eq!(raw(import.span), "syntax . ast");
    assert_eq!(raw(p.aliases[&import.span].span), "tree");
    let contract = &p.interfaces[0].methods[0];
    assert!(contract.public && contract.mutable && !contract.external);
    assert!(contract.body.is_empty());
    assert_eq!(
        raw(contract.span),
        "mut void Send(tree.Node item) throws Failure;"
    );
    assert!(p.types[0].key && p.enums[0].key);
    assert_eq!(p.types[0].implements[0].text, "tree.Named");
    assert_eq!(raw(p.types[0].implements[0].span), "tree . Named");
    assert_eq!(raw(p.enums[0].constraints[0].span), "where T : Key");
    let f = &p.functions[0];
    assert_eq!(f.borrowed.len(), 1);
    assert_eq!(f.borrowed[0].text, "S");
    assert_eq!(raw(f.type_params[1].span), "S");
    assert_eq!(raw(f.borrowed[0].span), "borrow // S\r\n S");
    assert_eq!(f.borrowed[0].span.end, f.type_params[1].span.end);
    assert_eq!(raw(f.constraints[0].span), "where S : tree . Named, Sink");
    assert_eq!(raw(f.constraints[0].parameter.span), "S");
    assert_eq!(f.constraints[0].bounds[0].text, "tree.Named");
    assert_eq!(raw(f.constraints[1].span), "where T : Key");
}

#[test]
fn contextual_names_and_collection_lookahead_do_not_reserve_ordinary_calls() {
    parse("key where<borrow>(int as) { let key = as; return items.Set(key, borrow); }").unwrap();
    assert_eq!(
        bad("int F() { let interface = 1; }").found.as_deref(),
        Some("interface")
    );
    for expr in ["Set<int>()", "Dictionary<K,V>.From(move b)", "b.Set(1, 2)"] {
        assert!(matches!(expression(expr).kind, ExprKind::Call(..)));
    }
    assert!(matches!(
        expression("Set < x && y > z").kind,
        ExprKind::Binary(BinOp::And, ..)
    ));
    let expr =
        expression("DictionaryBuilder<string, List<a.T?>> { key: [..xs[1..]], ..base, }[key]");
    let ExprKind::Index(target, _) = expr.kind else {
        panic!()
    };
    let ExprKind::Collection(name, args, items) = target.kind else {
        panic!()
    };
    assert_eq!(name.text, "DictionaryBuilder");
    assert_eq!(name.span, Span::new(0, name.text.len()));
    assert_eq!(args[1].ty.to_string(), "List<Option<a.T>>");
    assert!(matches!(items[1].kind, ExprKind::Spread(_)));
    let ExprKind::Pair(_, value) = &items[0].kind else {
        panic!()
    };
    let ExprKind::List(list) = &value.kind else {
        panic!()
    };
    assert!(
        matches!(&list[0].kind, ExprKind::Spread(s) if matches!(s.kind, ExprKind::Slice(_, Some(_), None)))
    );
}

#[test]
fn damaged_contracts_and_initializers_keep_later_declarations() {
    let source = "import broken as ; import ok as name;
        interface I { void X(int a; int Field; void Y(); }
        void F() { let d = Dictionary { key: , ..other, }; return Set { ..items; }
        key type After {}";
    let result = recover(source, 2);
    assert!(!result.stopped);
    assert_eq!(result.diagnostics.len(), 5, "{:?}", result.diagnostics);
    assert!(result.diagnostics.iter().all(|d| d.fixes.is_empty()));
    let p = result.program;
    assert_eq!(p.aliases.len(), 1);
    assert_eq!(p.aliases[&p.imports[0].span].text, "name");
    assert_eq!(p.interfaces[0].methods[1].name.text, "Y");
    assert_eq!(p.functions[0].body.len(), 2);
    assert_eq!(p.types[0].name.text, "After");
    let missing = recover("interface I { int Size(); int After() { return 1; }", 0);
    assert_eq!(missing.diagnostics.len(), 1);
    assert_eq!(missing.diagnostics[0].expected, ["}"]);
    assert_eq!(missing.program.functions[0].name.text, "After");
    let stray = recover("int F() { let xs = Set { key: F(1, 2), 3 }; return 1; }", 0);
    assert_eq!(stray.diagnostics.len(), 1);
    assert_eq!(stray.program.functions[0].body.len(), 2);
    let generic_contract = "interface I { void Run<T>(T x); } void After() {}";
    let recovered = recover(generic_contract, 0);
    assert!(recovered.diagnostics.is_empty());
    assert_eq!(
        recovered.program.interfaces[0].methods[0].type_params[0].text,
        "T"
    );
    assert_eq!(recovered.program.functions[0].name.text, "After");
    assert!(
        crate::sema::check(&recovered.program)
            .unwrap_err()
            .iter()
            .any(|d| d.code == "E1001" && d.primary.start == generic_contract.find("Run").unwrap())
    );
    for invalid in [
        "interface I { void Run() {} }",
        "interface I { pub void Run(); }",
        "interface I<borrow T> {}",
        "key mutable type A {}",
        "unique key type A {}",
        "void F() { return ..items; }",
    ] {
        let result = recover(&format!("{invalid} void After() {{}}"), 0);
        assert!(!result.diagnostics.is_empty(), "{invalid}");
        assert_eq!(
            result.program.functions.last().unwrap().name.text,
            "After",
            "{invalid}"
        );
    }
    let source = "type Bad<borrow S> { S Item; }";
    let error = parse(source).unwrap_err().remove(0);
    assert_eq!(error.code, "E1503");
    assert_eq!(&source[error.primary.start..error.primary.end], "borrow");
}

#[test]
fn trial_rollback_depth_and_diagnostic_limits() {
    let expr = expression("scanner.Make < List<Arm<int?> > > (a, G(b, c), d)");
    let ExprKind::Call(target, args) = expr.kind else {
        panic!()
    };
    assert_eq!(args.len(), 3);
    assert!(matches!(&args[1].expr.kind,ExprKind::Call(_,inner) if inner.len()==2));
    let ExprKind::Generic(base, types) = target.kind else {
        panic!()
    };
    assert!(matches!(base.kind, ExprKind::Member(..)));
    assert_eq!(types[0].ty.to_string(), "List<Arm<Option<int>>>");
    assert!(matches!(
        expression("a < b && c > d").kind,
        ExprKind::Binary(BinOp::And, ..)
    ));
    for unit in [
        "a < ",
        "a ?? ",
        "x => ",
        "[k] (x) => { return ",
        "x[",
        "(",
        "F(",
        "[",
        "[..",
        "Set { ",
        "Dictionary { k: ",
        "SetBuilder { ..",
        "match (a) { A => ",
        "{ yield ",
    ] {
        let source = format!(
            "int Before() {{}} void F() {{ return {}",
            unit.repeat(10_000)
        );
        let result = recover(&source, 9);
        assert!(result.stopped && !result.truncated);
        assert_eq!(result.program.functions.len(), 1);
        assert_eq!(result.diagnostics.len(), 1);
        assert_eq!(result.diagnostics[0].code, "E0006");
    }
    assert_eq!(
        bad(&format!(
            "{}int{} F() {{}}",
            "List<".repeat(64),
            ">".repeat(64)
        ))
        .code,
        "E0006"
    );
    for n in [100, 101] {
        let result = recover(
            &format!("void F() {{ {} }} void G() {{}}", "let x = ;".repeat(n)),
            0,
        );
        assert_eq!(result.diagnostics.len(), 100);
        assert_eq!(result.truncated, n > 100);
        assert_eq!(result.program.functions.len(), if n > 100 { 0 } else { 2 });
    }
}

#[test]
fn constructed_bounds_and_method_arguments_keep_their_own_spans() {
    let source = "\u{feff}// 类型\r\ninterface Sink<T> where T : Key { void Put(T x); }
        type Box<T> : api . Sink<List<T>> {
            U Pick<U, borrow S>(S s, U item) where S : api.Pair<T, U>, Named { return item; }
        }
        void F() { Make<Box<int>>()[0].Pick<List<int>, api.S>(s, xs); }";
    let p = parse_file(source, 5).unwrap();
    let raw = |span: Span| {
        assert_eq!(span.file, 5);
        &source[span.start..span.end]
    };
    let interface = &p.interfaces[0];
    assert_eq!(raw(interface.type_params[0].span), "T");
    assert_eq!(raw(interface.constraints[0].span), "where T : Key");
    let path = &p.types[0].implements[0];
    assert_eq!(path.text, "api.Sink");
    assert_eq!(raw(path.span), "api . Sink");
    assert_eq!(raw(path.full_span), "api . Sink<List<T>>");
    assert_eq!(raw(path.args[0].span), "List<T>");
    let method = &p.types[0].methods[0];
    assert_eq!(raw(method.borrowed[0].span), "borrow S");
    let bounds = &method.constraints[0].bounds;
    assert_eq!(raw(bounds[0].full_span), "api.Pair<T, U>");
    assert_eq!(raw(bounds[0].args[1].span), "U");
    assert_eq!(bounds[1].span, bounds[1].full_span);
    let StmtKind::Expr(call) = &p.functions[0].body[0].kind else {
        panic!()
    };
    let ExprKind::Call(target, _) = &call.kind else {
        panic!()
    };
    let ExprKind::Generic(member, args) = &target.kind else {
        panic!()
    };
    assert!(matches!(&member.kind, ExprKind::Member(_, n) if raw(n.span) == "Pick"));
    assert_eq!(raw(args[0].span), "List<int>");
    assert_eq!(raw(args[1].span), "api.S");
}

#[test]
fn signature_environment_is_distinct_from_parameter_and_capture_modes() {
    let source = "void F() {
        let fn: borrow mut fn(mut A, move B) -> T? throws io.Err =
            [limit, mut // 写入\r\n total] (mut a, move b) => { return a; };
        var alias = fn.Kind;
        let Pair { Value: x } = move pair;
    }";
    let p = parse(source).unwrap();
    let raw = |s: Span| &source[s.start..s.end];
    let body = &p.functions[0].body;
    let StmtKind::Bind {
        annotation: Some(ty),
        name,
        init,
        ..
    } = &body[0].kind
    else {
        panic!()
    };
    assert_eq!(name.text, "fn");
    assert_eq!(
        raw(ty.span),
        "borrow mut fn(mut A, move B) -> T? throws io.Err"
    );
    let Ty::Function(sig) = &ty.ty else { panic!() };
    assert_eq!(sig.mode, FnMode::BorrowMut);
    assert_eq!(sig.params[0].0, Mode::Mut);
    assert_eq!(sig.params[1].0, Mode::Move);
    assert!(matches!(sig.ret, Ty::Option(_)));
    assert_eq!(sig.throws, Some(Ty::Named("io.Err".into())));
    let ExprKind::Lambda(lambda) = &init.kind else {
        panic!()
    };
    assert_eq!(lambda.captures[0].mode, Mode::Read);
    assert_eq!(lambda.captures[1].mode, Mode::Mut);
    assert_eq!(raw(lambda.captures[1].span), "mut // 写入\r\n total");
    assert_eq!(raw(lambda.captures[1].name.span), "total");
    assert_eq!(lambda.params[0].mode, Mode::Mut);
    assert_eq!(lambda.params[1].mode, Mode::Move);
    let LambdaBody::Block(_, span) = &lambda.body else {
        panic!()
    };
    assert_eq!(raw(*span), "{ return a; }");
    assert!(matches!(
        body[1].kind,
        StmtKind::Bind {
            annotation: None,
            ..
        }
    ));
    assert!(matches!(body[2].kind, StmtKind::Destructure { .. }));
}

#[test]
fn generic_values_lambda_heads_and_comparisons_have_independent_lookahead() {
    let ExprKind::Call(_, args) = expression(
        "Run(Id<int>, ns.Id<fn(mut A, B) -> List<T?> throws E>, [x](a), [x] a => a > x, (x), fn<T>)"
    ).kind else { panic!() };
    assert_eq!(args.len(), 6);
    for i in [0, 1, 5] {
        assert!(matches!(args[i].expr.kind, ExprKind::Generic(..)));
    }
    assert!(
        matches!(&args[2].expr.kind, ExprKind::Call(t, _) if matches!(t.kind, ExprKind::List(_)))
    );
    let ExprKind::Lambda(lambda) = &args[3].expr.kind else {
        panic!()
    };
    assert!(
        matches!(&lambda.body, LambdaBody::Expr(e) if matches!(e.kind, ExprKind::Binary(BinOp::Gt, ..)))
    );
    assert!(matches!(args[4].expr.kind, ExprKind::Name(_)));
    assert!(matches!(
        expression("box.Value < a > b").kind,
        ExprKind::Binary(BinOp::Gt, ..)
    ));
    parse("fn(int) -> int Get() { let f = Id<int>; return ns.Id<int>; }").unwrap();
}

#[test]
fn damaged_heads_are_bounded_and_leave_following_code_intact() {
    for bad in [
        "[mut ] (x) => x",
        "[move x] x => x",
        "[] x => x",
        "[x,] y => y",
        "(move) => x",
    ] {
        let source = format!("void F() {{ Use({bad}); let good = 42; }} void After() {{}}");
        let parsed = recover(&source, 0);
        assert!(!parsed.stopped && !parsed.diagnostics.is_empty(), "{bad}");
        assert_eq!(parsed.program.functions[1].name.text, "After");
        assert!(
            matches!(&parsed.program.functions[0].body.last().unwrap().kind,
            StmtKind::Bind { name, .. } if name.text == "good")
        );
    }
    let parsed = recover("void F() { Use([mut ] x => x); let z: = 2; }", 0);
    assert_eq!(parsed.diagnostics.len(), 2);
    assert_eq!(parsed.diagnostics[0].found.as_deref(), Some("mut"));
    assert_eq!(parsed.diagnostics[1].expected, ["type"]);
    for fragment in ["fn() -> ", "fn(mut ", "borrow fn("] {
        let source = format!("void Good() {{}} {}int Bad() {{}}", fragment.repeat(1000));
        let parsed = recover(&source, 0);
        assert!(parsed.stopped);
        assert_eq!(parsed.program.functions.len(), 1);
        assert_eq!(parsed.diagnostics.len(), 1);
        assert_eq!(parsed.diagnostics[0].code, "E0006");
    }
}
