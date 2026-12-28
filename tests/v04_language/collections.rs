use super::*;

pub(super) const LOOKUP: &str = include_str!("lookup.lite");
pub(super) const ORDERED: &str = include_str!("ordered.lite");
pub(super) const VIEWS: &str = include_str!("views.lite");
pub(super) const SPREAD: &str = include_str!("spread.lite");
pub(super) const CLEANUP: &str = include_str!("cleanup.lite");

#[test]
fn a08_lookup_key_requires_key_and_from_consumes_builder() {
    Case::new(LOOKUP).check();
    reject(&LOOKUP.replace("key type", "type"), &["E1501"], "left: 20");
    let reused = LOOKUP.replace("return match", "entries.Clear(); return match");
    let d = reject(&reused, &["E0205"], "entries.Clear()");
    related(&d, &reused, "move entries");
}

#[test]
fn a08_ordered_updates_views_options_and_explicit_empty_collections() {
    Case::new(ORDERED).check();
    Case::new(VIEWS).check();
    Case::new(
        "int Main() {
        let a = Set<int>(); let b = Dictionary<string, int>();
        var c = SetBuilder<int>(); var d = DictionaryBuilder<string, int>();
        return a.Count + b.Count + c.Count + d.Count;
    }",
    )
    .check();
}

#[test]
fn a08_static_duplicate_keys_point_to_both_raw_byte_ranges() {
    for (first, duplicate) in [("\"名字\"", "\"名字\""), ("b'A'", "65"), ("42", "42")] {
        let src = format!(
            "// 中💡\r\nint Main() {{ let t = Dictionary {{ {first}: 1, {duplicate}: 2 }}; return t.Count; }}"
        );
        let d = reject(&src, &["E1602"], duplicate);
        let start = src.find(first).unwrap();
        let end = src.rfind(duplicate).unwrap();
        assert_eq!(d["primary"]["start"], end);
        assert_eq!(d["primary"]["end"], end + duplicate.len());
        assert!(
            d["related"]
                .as_array()
                .unwrap()
                .iter()
                .any(|r| r["file"] == "main.lite"
                    && r["start"] == start
                    && r["end"] == start + first.len()),
            "{d}"
        );
    }
}

#[test]
fn a08_known_spread_duplicate_does_not_overwrite_the_first_entry() {
    let src = r#"int Main() {
        let ops = Dictionary { ..Dictionary { "+": 10, "*": 20 }, "+": 99 };
        return ops.Count;
    }"#;
    let d = reject(src, &["E1602"], r#""+""#);
    related(&d, src, r#""+": 10"#);
}

#[test]
fn a08_cannot_mutate_or_consume_an_iterated_table() {
    for (init, stmt) in [
        ("DictionaryBuilder { 1: 2 }", "b[1] = 3;"),
        ("DictionaryBuilder { 1: 2 }", "b.Reserve(64);"),
        (
            "DictionaryBuilder { 1: 2 }",
            "let frozen = Dictionary<int, int>.From(move b);",
        ),
        ("DictionaryBuilder { 1: 2 }", "Change(mut b);"),
        ("SetBuilder { 1 }", "b.Clear();"),
        ("SetBuilder { 1 }", "let removed = b.Remove(x);"),
        ("SetBuilder { 1 }", "let frozen = Set<int>.From(move b);"),
    ] {
        let src = format!(
            "void Change(mut DictionaryBuilder<int,int> values) {{ values.Clear(); }}
            int Main() {{ var b = {init}; foreach (let x in b) {{ {stmt} break; }} return 0; }}"
        );
        let d = reject(&src, &["E0204"], stmt);
        related(&d, &src, "foreach (let x in b)");
    }
}

#[test]
fn a08_immutable_values_and_string_only_view_queries() {
    for stmt in [
        "var a = Dictionary { 1: 2 }; a[1] = 3;",
        "var a = Set { 1 }; a.Add(2);",
        "let a = Dictionary { 1: 2 }; let text = \"a\"; let x = a.TryGetView(text.ViewBytes(0, 1));",
        "let a = Set { 1 }; let text = \"a\"; let x = a.ContainsView(text.ViewBytes(0, 1));",
        "let a = Dictionary {};",
        "let a = Set {};",
    ] {
        reject(
            &format!("int Main() {{ {stmt} return 0; }}"),
            &["E1601", "E0108", "E1301", "E0104", "E1002", "E0202"],
            stmt,
        );
    }
}

#[test]
fn a09_spreads_and_partial_cleanup_check_without_gc() {
    Case::new(SPREAD).check();
    Case::new(CLEANUP).check();
}

#[test]
fn a09_spread_kind_and_element_types_must_match() {
    for expr in [
        "[..Set { 1 }]",
        "Set { ..[1] }",
        "Dictionary { ..Set { 1 } }",
        "Dictionary { 1: 2, ..Dictionary { 3: false } }",
        "Set { ..SetBuilder { 1 } }",
        "Dictionary { ..DictionaryBuilder { 1: 2 } }",
    ] {
        let src = format!("int Main() {{ let items = {expr}; return 0; }}");
        reject(&src, &["E1601", "E1301", "E0104"], expr);
    }
}
