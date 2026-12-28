use super::*;
use std::fmt::Write;

pub(super) const SCALARS: &str = include_str!("scalars.lite");
pub(super) const VIEWS: &str = include_str!("views.lite");
pub(super) const SAMPLE: &str = "A中💡Z";

// Supply independent expectations for both literal decoding and runtime conversion.
// The pure program must not acquire IO or GC through the ascii module.
pub(super) fn all_bytes() -> String {
    let mut program = String::from(
        r#"import std.ascii;
        int Promote(byte b) { return b; }
        int Read(int n) { return n; }
        bool Verify(byte b, int n, bool digit, bool hex, bool letter, bool space) {
            var wide = 0;
            wide = b;
            if (wide != n || Promote(b) != n || Read(b) != n || b.ToInt() != n) { return false; }
            if (b < -1 || b >= 256 || b + 1 != n + 1 || 1 + b != 1 + n || 0 - b != -n) { return false; }
            return match (byte.FromInt(n)) {
                Ok(x) => x == b && ascii.IsDigit(x) == digit && ascii.IsHexDigit(x) == hex
                    && ascii.IsLetter(x) == letter && ascii.IsWhitespace(x) == space,
                Err(_) => false
            };
        }
        int Main() {
    "#,
    );
    for n in 0u8..=255 {
        writeln!(
            program,
            r"if (!Verify(b'\x{n:02X}', {n}, {}, {}, {}, {})) {{ return {}; }}",
            n.is_ascii_digit(),
            n.is_ascii_hexdigit(),
            n.is_ascii_alphabetic(),
            n.is_ascii_whitespace(),
            u16::from(n) + 1
        )
        .unwrap();
    }
    program.push_str("return 0; }");
    program
}

#[test]
fn a06_all_byte_literals_and_dynamic_scalars_check() {
    Case::new("bytes", &all_bytes()).check(true, 0);
    Case::new("scalars", SCALARS).check(true, 0);
}

#[test]
fn a06_character_errors_retain_original_utf8_spans() {
    for literal in ["'💡'", r"'\u{1F4A1}'"] {
        let source = format!("\u{feff}// 中\r\nint Main() {{ return {literal}; }}");
        let result = Case::new("main", &source).check(true, 1);
        let d = &result["diagnostics"][0];
        assert!(!d["code"].as_str().unwrap().starts_with("E00"), "{d}");
        assert_eq!(span(&source, "main.lite", &d["primary"]), literal);
    }
    for (literal, code, offender) in [
        ("''", "E0009", "''"),
        ("'ab'", "E0009", "'ab'"),
        ("'👩‍💻'", "E0009", "'👩‍💻'"),
        ("b''", "E0009", "b''"),
        ("b'ab'", "E0009", "b'ab'"),
        ("b'中'", "E0010", "中"),
        ("b'ÿ'", "E0010", "ÿ"),
        (r"'\uD800'", "E0004", r"\uD800"),
        (r"'\u{110000}'", "E0004", r"\u{110000}"),
        (r"b'\xF'", "E0004", r"\xF"),
        (r"b'\u0041'", "E0004", r"\u"),
        (r"'\x41'", "E0004", r"\x"),
    ] {
        let source = format!("// 中\r\nint Main() {{ let x = {literal}; return 0; }}");
        let d = Case::new("main", &source).error(code);
        let bad = span(&source, "main.lite", &d["primary"]);
        assert!(
            bad.starts_with(offender) && literal.contains(bad),
            "{source}\n{d}"
        );
    }
    Case::new("main", "int Main() { let x = 'a\n; return 0; }").error("E0009");
}

#[test]
fn a06_no_implicit_narrowing_character_coercion_or_writable_promotion() {
    // A reserved helper name would make every negative below fail before
    // checking the actual expression, including the writable byte argument.
    let program = |stmt: &str| {
        format!(
            "void Use(byte b) {{}} void Put(mut int n) {{}} void F(bool flag) {{ {stmt} }} int Main() {{ return 0; }}"
        )
    };
    Case::new("main", &program("var n = 65; Put(mut n);")).check(true, 0);
    let source = program("var b = b'A'; Put(mut b);");
    let d = Case::new("main", &source).error("E0104");
    assert_eq!(d["expected_type"], "int");
    assert_eq!(d["actual_type"], "byte");
    assert_eq!(span(&source, "main.lite", &d["primary"]), "b");
    assert_eq!(d["primary"]["start"], source.rfind("b);").unwrap());
    for stmt in [
        "var b = b'A'; b = 65;",
        "var b = b'A'; b += 1;",
        "Use(1);",
        "let x = 'A' == b'A';",
        "let x = 'A' == 65;",
        "let x = 'A' + 1;",
        "let x = 'A' == \"A\";",
        "var b = StringBuilder(); b.AppendChar(65);",
        "Use({ if (flag) { yield b'A'; } yield 1; });",
        "Use({ if (flag) { yield 1; } yield b'A'; });",
    ] {
        semantic_error(&program(stmt));
    }
    Case::new("main","void Use(byte b) {} void F(bool flag) { Use({ if (flag) { yield b'A'; } yield b'B'; }); } int Main() { F(false); return 0; }").check(true,0);
}

#[test]
fn a07_every_constant_view_and_slice_uses_two_scalar_boundaries() {
    let mut counts = [0usize; 2];
    for start in 0..=SAMPLE.len() {
        for end in start..=SAMPLE.len() {
            let valid = SAMPLE.get(start..end).is_some();
            counts[usize::from(valid)] += 1;
            for method in ["ViewBytes", "SliceBytes"] {
                let expr = format!(r#""{SAMPLE}".{method}({start},{end})"#);
                let source = format!("int Main() {{ let x = {expr}; return 0; }}");
                let case = Case::new("main", &source);
                if valid {
                    case.check(true, 0);
                } else {
                    let d = case.error("E0903");
                    let bad = span(&source, "main.lite", &d["primary"]);
                    assert!(!bad.is_empty() && expr.contains(bad), "{expr}\n{d}");
                }
            }
        }
    }
    assert_eq!(counts, [40, 15]);
    for access in [
        "ViewBytes(-1,1)",
        "ViewBytes(8,4)",
        "ViewBytes(0,10)",
        "SliceBytes(9,0)",
        "ByteAt(-1)",
        "ByteAt(9)",
        "CharAtByte(2)",
        "CharAtByte(9)",
    ] {
        Case::new(
            "main",
            &format!(r#"int Main() {{ let x = "{SAMPLE}".{access}; return 0; }}"#),
        )
        .error("E0903");
    }
}

#[test]
fn a07_borrows_must_outlive_aliases_and_all_merge_paths() {
    Case::new("views", VIEWS).check(true, 0);
    for stmt in [
        r#"var s = "abc"; let v = s.ViewBytes(0,1);"#,
        r#"let v = ("a" + "bc").ViewBytes(0,1);"#,
        r#"let v = Make().ViewBytes(0,1);"#,
    ] {
        Case::new(
            "main",
            &format!(r#"string Make() {{ return "abc"; }} int Main() {{ {stmt} return 0; }}"#),
        )
        .error("E0901");
    }
    for decl in [
        r#"StringView Leak(string s) { let v = s.ViewBytes(0,1); let alias = v; return alias; }"#,
        r#"bool Leak(string s) { let v = { let t = s + "!"; let alias = t.ViewBytes(0,1); yield alias; }; return v.Equals("a"); }"#,
        r#"bool Leak(string s, bool flag) { let v = { if (flag) { yield s.ViewBytes(0,1); } let t = s + "!"; yield t.ViewBytes(0,1); }; return v.Equals("a"); }"#,
        r#"enum K { A, B } bool Leak(string s, K k) { let v = match (k) { K.A => s.ViewBytes(0,1), K.B => { let t = s + "!"; yield t.ViewBytes(0,1); } }; return v.Equals("a"); }"#,
    ] {
        let d = Case::new("main", &format!("{decl} int Main() {{ return 0; }}")).error("E0902");
        assert!(!d["related"].as_array().unwrap().is_empty(), "{decl}\n{d}");
    }
    for decl in [
        "type Hidden { StringView Word; }",
        "mutable type Node { StringView Word; mut Shared<Node>? Next; }",
        "enum Hidden { Word(StringView) }",
        r#"void F(StringView v) { print(v); }"#,
        r#"void F(StringView v) { print($"{v}"); }"#,
        r#"void F() { var b = StringBuilder(); let v = b.ViewBytes(0,1); }"#,
    ] {
        semantic_error(&format!("{decl} int Main() {{ return 0; }}"));
    }
}
