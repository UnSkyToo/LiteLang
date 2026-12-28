use super::*;

pub(super) const GENERICS: &str = include_str!("generics.lite");
pub(super) const OPTIONS: &str = include_str!("options.lite");

#[test]
fn a04_inference_substitution_and_same_instance_recursion() {
    Case::new(GENERICS).check();
}

#[test]
fn a04_unused_bodies_are_checked_for_arbitrary_values() {
    for (expr, code) in [("x.ByteLength", "E0108"), ("x + x", "E0104")] {
        let src = format!("T Bad<T>(T x) {{ return {expr}; }} int Main() {{ return 0; }}");
        Case::new(&src).error("main.lite", &["E1001", code], expr);
    }
    for decl in [
        "type Pair<T, T> { T Item; }",
        "type Bad<int> { int Item; }",
        "type Missing { Box<int, int> Item; }",
        "type Wrong<T> { T Item; T Convert<T>(T x) { return x; } }",
    ] {
        let src = format!("type Box<T> {{ T Value; }} {decl} int Main() {{ return 0; }}");
        reject(&src, "E1001", decl);
    }
}

#[test]
fn v05_method_parameters_have_their_own_substitution_and_cannot_shadow_the_owner() {
    let decl = "type Wrong<T> { T Item; U Convert<U>(U x) { return x; } }";
    Case::new(&format!("{decl} int Main() {{ return 0; }}")).check();
    Case::new(&format!(
        "{decl} int Main() {{ let item = Wrong<string>(\"x\"); return item.Convert<int>(42); }}"
    ))
    .check();
    let bad = "interface Sink { U Convert<U>(U x); } int Main() { return 0; }";
    reject(bad, "E1001", "Convert<U>");
}

#[test]
fn a04_value_constraints_apply_inside_wrappers() {
    for ty in [
        "StringView",
        "ListView<int>",
        "ListBuilder<int>",
        "StringBuilder",
        "Ticket",
        "State",
        "Shared<State>",
        "Option<ListView<int>>",
        "List<Ticket>",
        "void",
    ] {
        let src = format!(
            "unique type Ticket {{ int Id; }} mutable type State {{ mut int N; }}
             type Box<T> {{ T Value; }} void Read(Box<{ty}> x) {{}} int Main() {{ return 0; }}"
        );
        reject(&src, "E1001", &format!("Box<{ty}>"));
    }
}

#[test]
fn a04_inference_cannot_guess_a_promotion_or_use_the_return_target() {
    let defs = "T Pick<T>(T a, T b) { return a; } T? Empty<T>() { return None; }";
    for (body, site) in [
        ("int Main() { return Pick(b'A', 66); }", "Pick(b'A', 66)"),
        (
            "int? Get() { return Empty(); } int Main() { return 0; }",
            "Empty()",
        ),
        (
            "int Main() { let x = Pick(None, None); return 0; }",
            "Pick(None, None)",
        ),
    ] {
        reject(&format!("{defs} {body}"), "E1002", site);
    }
}

#[test]
fn a04_containers_and_nominal_ids_are_invariant() {
    let source =
        "void Use(List<int> xs) {} int Main() { let bytes = [b'x']; Use(bytes); return 0; }";
    let d = reject(source, "E0104", "bytes");
    assert_eq!(d["expected_type"], "List<int>");
    assert_eq!(d["actual_type"], "List<byte>");
    let source = "type ExprId { int N; } type BlockId { int N; } type Arm<T> { T Body; }
        int Main() { var arms = ListBuilder<Arm<BlockId>>(); let x = Arm<ExprId>(ExprId(1));
        arms.Add(x); return 0; }";
    let d = Case::new(source).error("main.lite", &["E0104", "E1301"], "x");
    assert_eq!(d["expected_type"], "Arm<BlockId>");
    assert_eq!(d["actual_type"], "Arm<ExprId>");
}

#[test]
fn a04_infinite_layouts_and_expanding_instances_terminate() {
    for decl in [
        "type Loop<T> { Loop<T> Next; }",
        "type Loop<T> { Other<T> Next; } enum Other<T> { Again(Loop<T>) }",
    ] {
        let src = format!("{decl} void Read(Loop<int> x) {{}} int Main() {{ return 0; }}");
        reject(&src, "E1003", decl);
    }
    for decl in [
        "int Grow<T>(T x) { return Grow([x]); }",
        "int Grow<T>(T x) { return Next([x]); } int Next<T>(T x) { return Grow(x); }",
    ] {
        let src = format!("{decl} int Main() {{ return Grow(1); }}");
        let d = reject(&src, "E1003", decl);
        assert!(d.to_string().contains("Grow"), "{d}");
    }
}

#[test]
fn a05_option_alias_patterns_and_mapped_failure() {
    Case::new(OPTIONS).check();
    let src = "int Main() { return match (Some(0)) { Option<int>.Some(n) => n }; }";
    assert_eq!(
        reject(src, "E0701", "match")["missing_variants"],
        json!(["None"])
    );
}

#[test]
fn a05_no_silent_wrapping_unwrapping_or_missing_value_propagation() {
    for (decl, site, legacy) in [
        ("int? Get() { return 42; }", "42", "E0104"),
        ("int? Get() { return null; }", "null", "E0104"),
        ("void Bad() { let x = None; }", "None", "E1101"),
        ("int Get(int? n) { return n; }", "n;", "E0104"),
        (
            "int Get(string? s) { return s.ByteLength; }",
            "s.ByteLength",
            "E0108",
        ),
        (
            "int Get() throws Fault { return Some(3)?; }",
            "Some(3)?",
            "E0801",
        ),
        ("int Get() { return 1 ?? 2; }", "1 ?? 2", "E1101"),
    ] {
        let src = format!("enum Fault {{ Bad }} {decl} int Main() {{ return 0; }}");
        Case::new(&src).error("main.lite", &["E1101", legacy], site);
    }
}

#[test]
fn a05_optional_access_never_swallows_throws() {
    let src = "enum Fault { Bad } type Info { int Size; }
        Info Load() throws Fault { return Info(1); }
        int Read() throws Fault { return Load()?.Size; } int Main() { return 0; }";
    reject(src, "E1102", "Load()?.Size");
    Case::new(&src.replace("Load()?.Size", "(Load()?).Size")).check();
    for method in [
        "void Act() {}",
        "int Act() throws Fault { throw Fault.Bad; }",
    ] {
        let src = format!(
            "enum Fault {{ Bad }} type Item {{ int Id; {method} }}
            void Use(Item? x) {{ let n = x?.Act(); }} int Main() {{ return 0; }}"
        );
        reject(&src, "E1101", "x?.Act()");
    }
}
