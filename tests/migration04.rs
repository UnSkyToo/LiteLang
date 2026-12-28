//! v0.3 -> v0.4 compatibility at the public in-memory check boundary.
use lite::ast::Span;

#[test]
fn repeated_declarations_keep_the_first_site() {
    // Byte offsets from the v0.3 resolver baseline, with LF and no BOM.
    let source = "int Score(){return 1;}\nint Score(){return 2;}\nint Score(){return 3;}\nint Main(){return Score();}";
    let errors = lite::check(source, true).unwrap_err();
    assert_eq!(errors.len(), 2, "{errors:?}");
    for (d, at) in errors.iter().zip([27, 50]) {
        assert_eq!(d.code, "E0101");
        assert_eq!(d.primary, Span::new(at, at + 5));
        assert_eq!(d.related[0].0, Span::new(4, 9), "{d:?}");
    }
}

#[test]
fn nested_bindings_need_distinct_names_but_siblings_can_reuse_them() {
    let parameter = "int Read(int x) { if (true) { let x = 1; return x; } return x; } int Main() { return Read(0); }";
    let errors = lite::check(parameter, true).unwrap_err();
    let outer = parameter.find("x)").unwrap();
    let inner = parameter.find("x =").unwrap();
    assert_eq!(errors[0].code, "E1401");
    assert_eq!(errors[0].primary, Span::new(inner, inner + 1));
    assert_eq!(errors[0].related[0].0, Span::new(outer, outer + 1));

    for (outer, inner) in [
        (
            "let x = 41;",
            "if (true) { let item = x + 1; return item; }",
        ),
        ("let x = Some(42);", "if (let item = x) { return item; }"),
        ("let x = [42];", "foreach (let item in x) { return item; }"),
        (
            "let x = Some(42);",
            "match (x) { Option<int>.Some(item) => { return item; } Option<int>.None => {} }",
        ),
        (
            "let x = Box(42);",
            "if (true) { let Box { N: item } = x; return item; }",
        ),
    ] {
        let source = format!(
            "\u{feff}// 名字\r\ntype Box {{ int N; }} int Main() {{ {outer} {inner} return 0; }}"
        );
        lite::check(&source, true).unwrap();
        let first = source.find("x =").unwrap();
        let second = source.find("item").unwrap();
        let shadow = source.replace("item", "x");
        let errors = lite::check(&shadow, true).unwrap_err();
        let d = errors
            .iter()
            .find(|d| d.code == "E1401")
            .unwrap_or_else(|| panic!("{shadow}\n{errors:?}"));
        assert_eq!(d.primary, Span::new(second, second + 1), "{shadow}");
        assert_eq!(d.related[0].0, Span::new(first, first + 1), "{shadow}");
    }
    lite::check(
        "int Main() { if (true) { let x = 42; return x; } else { let x = 0; return x; } }",
        true,
    )
    .unwrap();
}

#[test]
fn new_reserved_names_do_not_reserve_fields_methods_or_contextual_words() {
    let source = "int Main() { let interface = 1; return 0; }";
    let errors = lite::check(source, true).unwrap_err();
    let at = source.find("interface").unwrap();
    assert_eq!(errors[0].code, "E0005");
    assert_eq!(errors[0].primary, Span::new(at, at + "interface".len()));
    for name in [
        "Dictionary",
        "DictionaryBuilder",
        "Set",
        "SetBuilder",
        "KeyValuePair",
        "InsertResult",
        "Key",
        "Equatable",
    ] {
        let source = format!("type {name} {{ int N; }} int Main() {{ return 0; }}");
        let errors = lite::check(&source, true).unwrap_err();
        assert_eq!(errors[0].code, "E0101", "{source}");
        assert_eq!(errors[0].primary, Span::new(5, 5 + name.len()));
    }
    // Former top-level helper in the v0.2 byte-promotion tests.
    let source = "void Set(mut int n) {} int Main() { var n = 0; Set(mut n); return n; }";
    let errors = lite::check(source, true).unwrap_err();
    assert_eq!(errors[0].code, "E0101");
    assert_eq!(errors[0].primary, Span::new(5, 8));
    lite::check(
        "type Entry { int Key; }
         int Main() {
             let key = Entry(42);
             let borrow = key.Key;
             let where = borrow;
             let as = where;
             var b = ListBuilder<int>();
             b.Add(0); b.Set(0, as);
             return b[0];
         }",
        true,
    )
    .unwrap();
}

#[test]
fn structural_equality_still_requires_matching_types_and_comparable_fields() {
    let ids = "type SymbolId { int Domain; int Index; } type NameId { int Domain; int Index; }";
    lite::check(
        &format!("{ids} int Main() {{ if (Some(SymbolId(1, 0)) == Some(SymbolId(1, 0))) {{ return 42; }} return 0; }}"),
        true,
    )
    .unwrap();
    for (decl, comparison) in [
        (ids, "SymbolId(1, 0) == NameId(1, 0)"),
        (
            "type Hidden { List<int> Items; }",
            "Hidden([1]) == Hidden([1])",
        ),
        ("enum K { One, Two(List<int>) }", "K.One == K.One"),
        ("", "Some([1]) == Some([1])"),
    ] {
        let source = format!("{decl} int Main() {{ let eq = {comparison}; return 0; }}");
        check_incomparable(&source, comparison);
    }
    check_incomparable(
        "bool Same<T>(T a, T b) { return a == b; } int Main() { return 0; }",
        "a == b",
    );
}

fn check_incomparable(source: &str, comparison: &str) {
    let errors = lite::check(source, true).unwrap_err();
    let start = source.find(comparison).unwrap();
    let d = &errors[0];
    assert!(matches!(d.code, "E0104" | "E1501"), "{source}\n{errors:?}");
    assert_eq!(
        d.primary,
        Span::new(start, start + comparison.len()),
        "{source}\n{errors:?}"
    );
}

#[test]
fn entry_signatures_are_alternatives_not_overloads() {
    let plain = "int Main() { return 42; }";
    let with_args = "int Main(List<string> args) { return args.Count; }";
    for source in [plain, with_args] {
        lite::check(source, true).unwrap();
    }
    let both = format!("{plain}\n{with_args}");
    let errors = lite::check(&both, true).unwrap_err();
    let second = both.rfind("Main").unwrap();
    assert!(
        errors.iter().any(|d| d.code == "E0101"
            && d.primary == Span::new(second, second + 4)
            && d.related.iter().any(|r| r.0 == Span::new(4, 8))),
        "{errors:?}"
    );
}
