use super::*;

pub(super) const SUM: &str = include_str!("sum.lite");
pub(super) const LISTS: &str = include_str!("lists.lite");
pub(super) const LOOPS: &str = include_str!("loops.lite");

#[test]
fn a08_stable_lists_allow_subviews_and_explicit_copies() {
    Case::new(
        "int First(ListView<int> v) { let alias = v; return alias[0]; }
        List<int> Tail(List<int> xs) { let part = xs[1..]; return part[..].ToOwned(); }
        int Main() { let xs = Tail([1, 2, 3]); return First(xs.View(0, 2)[1..]); }",
    )
    .check();
}

#[test]
fn a08_views_need_a_stable_source_and_cannot_escape() {
    for stmt in [
        "var a = [1]; let v = a[..];",
        "let v = [1, 2][..];",
        "let v = List<int>().View(0, 0);",
    ] {
        reject(&format!("int Main() {{ {stmt} return 0; }}"), "E0901", stmt);
    }
    let src = "int Main() { var b = ListBuilder<int>(); let v = b[..]; return 0; }";
    Case::new(src).error("main.lite", &["E0901", "E1301"], "b[..]");
    for decl in [
        "type Bad { ListView<int> Saved; }",
        "enum Bad { Saved(ListView<int>) }",
        "ListView<int> Bad(List<int> xs) { return xs[..]; }",
        "void Bad() { let v = { let a = [1]; yield a[..]; }; print($\"{v.Count}\"); }",
        "void Bad(bool flag) { let xs = [1]; let v = { if (flag) { let a = [2]; yield a[..]; } yield xs[..]; }; let n = v.Count; }",
    ] {
        reject(&format!("{decl} int Main() {{ return 0; }}"), "E0902", decl);
    }
}

#[test]
fn a09_snapshot_queries_empty_and_nested_lists() {
    Case::new(SUM).check();
    Case::new(LISTS).check();
    let src = SUM.replace("let part", "b.Add(8); let part");
    let d = reject(&src, "E0205", "b.Add(8)");
    related(&d, "main.lite", &src, "move b");
}

#[test]
fn a09_static_bounds_do_not_apply_to_safe_queries() {
    for expr in [
        "a[3]", "a[^0]", "a[-1]", "a[2..1]", "a[..4]", "a[^4..]", "a.Get(3)",
    ] {
        let src = format!("int Main() {{ let a = [10,20,30]; let x = {expr}; return 0; }}");
        reject(&src, "E1302", expr);
    }
    for stmt in ["b.Reserve(-1);", "b.RemoveLast();"] {
        reject(
            &format!("int Main() {{ var b = ListBuilder<int>(); {stmt} return 0; }}"),
            "E1302",
            stmt,
        );
    }
}

#[test]
fn a09_only_builders_support_plain_index_assignment() {
    for stmt in [
        "var a = [1]; a[0] = 2;",
        "let a = [1]; let v = a[..]; v[0] = 2;",
        "var b = ListBuilder<int>(); b.Add(1); b[0] += 1;",
        "let a = [];",
    ] {
        reject(&format!("int Main() {{ {stmt} return 0; }}"), "E1301", stmt);
    }
    let src = "void Use(mut int n) {} int Main() { var b = ListBuilder<int>(); b.Add(1); Use(mut b[0]); return 0; }";
    Case::new(src).error("main.lite", &["E0206", "E1301"], "mut b[0]");
}

#[test]
fn a09_text_still_needs_explicit_utf8_operations() {
    for expr in ["s[0]", "s[0..1]"] {
        let src = format!("int Main() {{ let s = \"中\"; let x = {expr}; return 0; }}");
        let d = reject(&src, "E0008", expr);
        assert!(d.to_string().contains("UTF-8"), "{d}");
    }
}

#[test]
fn a10_loops_borrow_collections_and_save_values() {
    Case::new(LOOPS).check();
}

#[test]
fn a10_iteration_forbids_mutation_rebinding_and_consumption() {
    for stmt in [
        "b.Add(x);",
        "b.Clear();",
        "b.Set(0, 1);",
        "b[0] = 3;",
        "b.Reserve(50);",
        "b = ListBuilder<int>();",
        "Change(mut b);",
        "let xs = List<int>.From(move b);",
    ] {
        let src = format!(
            "void Change(mut ListBuilder<int> items) {{ items.Clear(); }}
            int Main() {{ var b = ListBuilder<int>(); b.Add(1);
                foreach (let x in b) {{ {stmt} break; }} return 0; }}"
        );
        let d = reject(&src, "E0204", stmt);
        related(&d, "main.lite", &src, "foreach (let x in b)");
    }
}

#[test]
fn a10_elements_are_read_only_and_jumps_require_a_loop() {
    for stmt in ["break;", "continue;"] {
        reject(&format!("int Main() {{ {stmt} return 0; }}"), "E1303", stmt);
    }
    for stmt in ["x = 1;", "Use(mut x);"] {
        let src = format!(
            "void Use(mut int n) {{}} int Main() {{ foreach (let x in [1]) {{ {stmt} }} return 0; }}"
        );
        Case::new(&src).error("main.lite", &["E0201", "E0202", "E1303"], stmt);
    }
}
