use super::*;

const PRIVACY: &[&str] = &["E0604", "E1201"];

#[test]
fn a06_ast_api_exposes_operations_without_the_representation() {
    let case = Case::ast(MAIN);
    case.check();
    let api = case.report(&["api", "ast.lite", "--no-gc"], 0);
    for name in ["ExprId", "Tree", "Builder"] {
        let ty = named(&api["types"], name);
        assert_eq!(ty["constructible"], false);
        assert_eq!(ty["unique"], name == "Builder");
        assert_eq!(ty["fields"], json!([]));
    }
    let add = named(&named(&api["types"], "Builder")["methods"], "Add");
    assert_eq!(add["receiver"], "mut");
    assert!(add["return_type"].as_str().unwrap().ends_with("ExprId"));
    assert_eq!(
        named(&api["functions"], "Finish")["params"][0]["mode"],
        "move"
    );
}

#[test]
fn a06_ids_are_issued_only_by_ast_and_finish_consumes_the_owner() {
    for expr in ["ast.ExprId(1)", "left with { Index = 1 }"] {
        let main = MAIN.replace("First(ids[1..]) ?? left", expr);
        let d = Case::ast(&main).error("main.lite", PRIVACY, expr);
        if expr.starts_with("ast.") {
            related(&d, "ast.lite", AST, "type ExprId");
        }
    }
    let main = MAIN.replace("let sum", "builder.Add(8); let sum");
    let d = Case::ast(&main).error("main.lite", &["E0205"], "builder.Add(8)");
    related(&d, "main.lite", &main, "move builder");
}

const MODEL: &str = "
    type Hidden { int Key; }
    pub type Point { pub int X; pub int Y; pub constructor; }
    pub type Range { pub int Start; pub int End; }
    pub mutable type State { pub mut int N; }
    pub type Item {
        Hidden Data;
        int Secret() { return this.Data.Key; }
        pub int Get() { return this.Secret(); }
    }
    pub Range Span() { return Range(1, 2); }
    pub Item Make() { return Item(Hidden(39)); }
    pub T? Maybe<T>(T x) { return Some(x); }
";

#[test]
fn a06_public_fields_are_readable_without_constructor_access() {
    let case = Case::new(
        "import model;
        int Main() {
            let model.Range { End: y, Start: x } = model.Span();
            let p = model.Point(x, y);
            let n = model.Maybe(model.Make().Get()) ?? 0;
            return p.X + p.Y + n;
        }",
    );
    case.write("model.lite", MODEL);
    case.check();
    let api = case.report(&["api", "model.lite", "--no-gc"], 0);
    assert_eq!(named(&api["types"], "Point")["constructible"], true);
    assert_eq!(named(&api["types"], "Range")["constructible"], false);
    let item = named(&api["types"], "Item");
    assert_eq!(item["fields"], json!([]));
    assert_eq!(item["methods"].as_array().unwrap().len(), 1);
    named(&item["methods"], "Get");
    assert!(
        !api["types"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t["name"] == "Hidden")
    );
    let maybe = named(&api["functions"], "Maybe");
    assert_eq!(maybe["return_type"], "Option<T>");
    assert_eq!(
        maybe["type_parameters"],
        json!([{"name":"T","constraint":"value"}])
    );
}

#[test]
fn a06_neither_shared_with_nor_discarding_grants_access() {
    for stmt in [
        "let r = model.Range(2, 1);",
        "let r = model.Span() with { End = -1 };",
        "var s = shared model.State(1);",
        "let k = model.Make().Data;",
        "let n = model.Make().Secret();",
        "let model.Item { Data: _ } = model.Make();",
    ] {
        let case = Case::new(&format!("import model; int Main() {{ {stmt} return 0; }}"));
        case.write("model.lite", MODEL);
        case.error("main.lite", PRIVACY, stmt);
    }
}

#[test]
fn a06_private_types_cannot_escape_public_signatures() {
    for decl in [
        "pub type Bad { pub List<Hidden> Items; }",
        "pub type Bad { int Id; pub void Call(Hidden arg) {} }",
        "pub enum Bad { SomeValue(Option<Hidden>) }",
        "pub Hidden? Get() { return None; }",
    ] {
        let src = format!("type Hidden {{ int Key; }}\n{decl}");
        let case = Case::new("import model; int Main() { return 0; }");
        case.write("model.lite", &src);
        let d = case.error("model.lite", &["E0604"], decl);
        related(&d, "model.lite", &src, "type Hidden");
    }
    for ty in [
        "pub type Bad { int X; pub constructor; }",
        "pub type Bad { pub int X; pub constructor; pub constructor; }",
    ] {
        Case::new(&format!("{ty} int Main() {{ return 0; }}")).error("main.lite", PRIVACY, ty);
    }
    reject(
        "import std.io; int Main() { io.RawFlush(); return 0; }",
        "E0604",
        "io.RawFlush",
    );
}

const OWNERS: &str = "
    unique mutable type Buffers { mut ListBuilder<int> Values; mut StringBuilder Scratch; }
    Buffers Start() { return Buffers(ListBuilder<int>(), StringBuilder()); }
    bool Take(move Buffers b) { return true; }
";

#[test]
fn a07_owners_cannot_be_copied_split_or_taken_from_a_borrow() {
    for decl in [
        "type Bad { Buffers Field; }",
        "enum Bad { Item(Buffers) }",
        "void Use(Buffers b) { Take(move b); }",
        "void Use(mut Buffers b) { Take(move b); }",
        "void Use(Buffers b) { let Buffers { Values: _, Scratch: _ } = move b; }",
        "Buffers Use(Buffers b) { return move b; }",
        "void Use() { var b = Start(); let c = b; }",
        "void Use() { var b = Start(); let c = move b.Values; }",
        "void Use() { var b = Start(); b = move b; }",
    ] {
        reject(
            &format!("{OWNERS} {decl} int Main() {{ return 0; }}"),
            "E0203",
            decl,
        );
    }
}

#[test]
fn a07_deconstruction_names_every_field_exactly_once() {
    for bindings in [
        "Values: a, Values: b, Scratch: _",
        "Values: a, Scratch: a",
        "Values: a, ..",
        "Values: a",
    ] {
        let stmt = format!("let Buffers {{ {bindings} }} = move b;");
        let src = format!("{OWNERS} int Main() {{ let b = Start(); {stmt} return 0; }}");
        let codes = if bindings.ends_with("..") {
            &["E1202", "E0005"][..]
        } else {
            &["E1202"][..]
        };
        let d = Case::new(&src).error("main.lite", codes, &stmt);
        if bindings == "Values: a" {
            assert_eq!(d["missing_fields"], json!(["Scratch"]));
            related(&d, "main.lite", &src, "StringBuilder Scratch");
        }
    }
}

#[test]
fn a07_only_reachable_owners_can_be_used_after_a_merge() {
    for stmt in [
        "if (flag) { Take(move b); }",
        "let ok = flag && Take(move b);",
        "let ok = { if (flag) { yield Take(move b); } yield true; };",
        "if (flag) { let Buffers { Scratch: _, Values: _ } = move b; }",
    ] {
        let src = format!(
            "{OWNERS} void Use(bool flag) {{ var b = Start(); {stmt} b.Values.Add(1); }}
            int Main() {{ Use(false); return 0; }}"
        );
        let d = reject(&src, "E0205", "b.Values.Add(1)");
        related(&d, "main.lite", &src, "move b");
    }
    Case::new(&format!(
        "{OWNERS} void Use(bool flag) {{
        var b = Start(); if (flag) {{ Take(move b); return; }} b.Values.Add(1);
        if (flag) {{ Take(move b); b = Start(); }} Take(move b);
    }} int Main() {{ Use(false); return 0; }}"
    ))
    .check();
}

pub(super) const SCANNER: &str = "
    pub enum Fault { Stop }
    pub mutable type Cursor { pub mut int At; pub constructor; }
    pub int Next(string source, mut Cursor cursor) throws Fault {
        cursor.At += 1;
        if (cursor.At == source.ByteLength) { throw Fault.Stop; }
        return cursor.At;
    }
";

pub(super) const FIELDS: &str = r#"import scanner;
    mutable type State { mut scanner.Cursor A; mut scanner.Cursor B; }
    mutable type Parser { string Source; mut scanner.Cursor Cursor; mut State Data; }
    void Update(mut scanner.Cursor a, mut scanner.Cursor b) { a.At += 10; b.At += 20; }
    int Advance(mut Parser p) throws scanner.Fault {
        Update(mut p.Data.A, mut p.Data.B);
        return scanner.Next(p.Source, mut p.Cursor)?;
    }
    int Main() {
        var p = Parser("a", scanner.Cursor(0), State(scanner.Cursor(1), scanner.Cursor(2)));
        match (Advance(mut p)) {
            Ok(_) => { return 1; }
            Err(_) => { print($"{p.Cursor.At} {p.Data.A.At} {p.Data.B.At}"); }
        }
        return 0;
    }"#;

#[test]
fn a08_sibling_fields_can_be_borrowed_across_modules() {
    let case = Case::new(FIELDS);
    case.write("scanner.lite", SCANNER);
    case.check();
}

#[test]
fn a08_paths_include_ancestors_and_implicit_method_receivers() {
    for (call, first, second) in [
        (
            "Swap(mut p.N, mut p.N)",
            ("mut p.N,", "p.N", "write"),
            ("mut p.N", "p.N", "write"),
        ),
        (
            "Inspect(p, mut p.N)",
            ("(p,", "p", "read"),
            ("mut p.N", "p.N", "write"),
        ),
        (
            "Use(mut p.N, p.Read())",
            ("mut p.N,", "p.N", "write"),
            ("p.Read()", "p", "read"),
        ),
        (
            "p.Tree.Add(Parse(mut p))",
            ("p.Tree", "p.Tree", "write"),
            ("mut p", "p", "write"),
        ),
    ] {
        let src = format!(
            "unique mutable type Parser {{
            mut int N; mut ListBuilder<int> Tree;
            int Read() {{ return this.N; }}
        }}
        void Swap(mut int x, mut int y) {{}}
        void Inspect(Parser x, mut int n) {{}}
        void Use(mut int n, int x) {{}}
        int Parse(mut Parser x) {{ return x.N; }}
        void Visit(mut Parser p) {{ {call}; }}
        int Main() {{ return 0; }}"
        );
        let d = reject(&src, "E0204", second.0);
        related(&d, "main.lite", &src, first.0);
        let paths = d["paths"].as_array().unwrap();
        assert_eq!(paths.len(), 2);
        for (actual, (site, path, mode)) in paths.iter().zip([first, second]) {
            assert_eq!(actual["path"], path, "{d}");
            assert_eq!(actual["mode"], mode, "{d}");
            assert!(overlaps(&actual["site"], "main.lite", &src, site), "{d}");
        }
    }
}
