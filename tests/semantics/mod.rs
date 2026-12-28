use super::{Case, example, span_text};
use serde_json::Value;

fn accepted(source: &str) {
    Case::new("valid", source).json("check", &[], 0);
}

fn rejected(source: &str) -> Value {
    let result = Case::new("invalid", source).json("check", &[], 1);
    let diagnostic = result["diagnostics"][0].clone();
    // A syntax error in a fixture must not masquerade as a semantic failure.
    assert!(
        !diagnostic["code"].as_str().unwrap().starts_with("E00"),
        "{source}\n{result}"
    );
    diagnostic
}

#[test]
fn declarations_scopes_control_flow_and_types() {
    let shadow = r#"
        int F(bool b) { if (b) { return 1; } else { return 2; } }
        int Main() {
            var n = 0;
            while (n < 3) { n += F(n == 0); }
            if (n >= 3) { let n = 1; return n; }
            return 0;
        }
    "#;
    let d = rejected(shadow);
    assert_eq!(d["code"], "E1401");
    assert_eq!(span_text(shadow, &d["primary"]), "n");
    assert_eq!(d["primary"]["start"], shadow.find("n = 1").unwrap());
    assert_eq!(d["related"][0]["start"], shadow.find("n = 0").unwrap());
    assert_eq!(span_text(shadow, &d["related"][0]), "n");
    accepted(&shadow.replace("let n = 1; return n;", "let result = 1; return result;"));
    for source in [
        "void Main() {}",
        "int main() { return 0; }",
        "int Main(int x) { return x; }",
        "int Main() { return 0; } int Main() { return 1; }",
        "int F(bool b) { if (b) { return 1; } } int Main() { return 0; }",
        "int Main() { let n = 1; let n = 2; return n; }",
        "int Main() { if (true) { let n = 1; } return n; }",
        "int Main() { if (1) { return 0; } return 1; }",
        "int Main() { while (0) {} return 0; }",
        "int Main() { return true; }",
        "int Main() { return true + 1; }",
        "int Main() { var n = 0; n = false; return n; }",
        "int Main() { if (1 == true) {} return 0; }",
        "int Main() { if (true && 1) {} return 0; }",
    ] {
        rejected(source);
    }
    for source in [
        "int Main() { let x; return 0; }",
        "int Main() { return 0 }",
        "int Main() { let 中文 = 1; return 0; }",
        "int Main() { let s = \"abc; return 0; }",
    ] {
        Case::new("syntax", source).json("check", &[], 1);
    }
}

#[test]
fn checked_i32_constant_expressions() {
    accepted("int Main() { let low = -2147483648; return 2147483647; }");
    for expr in [
        "2147483648",
        "2147483647 + 1",
        "-2147483648 - 1",
        "-(-2147483648)",
        "65536 * 65536",
        "1 / (2 - 2)",
        "1 % 0",
        "-2147483648 / -1",
    ] {
        rejected(&format!("int Main() {{ return {expr}; }}"));
    }
}

#[test]
fn binding_type_field_and_receiver_permissions() {
    for (ty, decl) in [
        (
            "Point",
            "type Point { int X; int Read() { return this.X; } }",
        ),
        (
            "Counter",
            "mutable type Counter { mut int X; int Read() { return this.X; } mut void Inc() { this.X += 1; } }",
        ),
    ] {
        for binding in ["let", "var"] {
            let program = |stmt: &str| {
                format!("{decl} int Main() {{ {binding} p = {ty}(1); {stmt} return p.Read(); }}")
            };
            accepted(&program(""));
            let rebind = program(&format!("p = {ty}(2);"));
            if binding == "var" {
                accepted(&rebind);
            } else {
                rejected(&rebind);
            }
            let write = program("p.X = 2;");
            if ty == "Counter" && binding == "var" {
                accepted(&write);
            } else {
                rejected(&write);
            }
            if ty == "Counter" {
                let call = program("p.Inc();");
                if binding == "var" {
                    accepted(&call);
                } else {
                    rejected(&call);
                }
            }
        }
    }
    rejected("type T { mut int X; } int Main() { return 0; }");
    rejected("type T { int X; mut void Change() {} } int Main() { return 0; }");
    let player = example("player");
    let readonly = player.replace("mut void Damage", "void Damage");
    let d = rejected(&readonly);
    assert_eq!(span_text(&readonly, &d["primary"]), "this.HP");
    assert_eq!(d["primary"]["start"], readonly.find("this.HP -=").unwrap());
    rejected(&player.replace("mut int HP;", "int HP;"));
    rejected(&player.replace("Hit(mut player);", "player.Name = \"new\";"));
}

#[test]
fn nested_writes_and_immutable_layouts() {
    let nested = r#"
        mutable type Bag { mut int Count; mut void Add() { this.Count += 1; } }
        mutable type Player { mut Bag Items; }
        int Main() { var p = Player(Bag(0)); p.Items.Add(); return p.Items.Count; }
    "#;
    accepted(nested);
    let readonly = nested.replace("mut Bag", "Bag");
    rejected(&readonly);
    rejected(&readonly.replace("p.Items.Add();", "p.Items.Count = 1;"));
    let d = rejected(
        "type Snapshot { Entry Item; } type Entry { Player Owner; }
        mutable type Player { mut int HP; } int Main() { return 0; }",
    );
    let message = d["message"].as_str().unwrap();
    assert!(
        message.contains("Snapshot.Item")
            && message.contains("Entry.Owner")
            && message.contains("Player"),
        "{d}"
    );
    rejected("type A { B Next; } type B { A Next; } int Main() { return 0; }");
    rejected("type A { StringBuilder Text; } int Main() { return 0; }");
}

#[test]
fn with_requires_an_immutable_record_and_distinct_well_typed_fields() {
    let point = "type P { int X; bool Y; } int Main() {
        var p = P(1, true); p = p with { X = 2 }; return p.X; }";
    accepted(point);
    for edit in ["X = 1, X = 2", "Z = 1", "X = true"] {
        rejected(&point.replace("X = 2", edit));
    }
    rejected(&point.replace("type P", "mutable type P"));
    rejected(&point.replace("P(1, true)", "P(true, 1)"));
    rejected(&point.replace("P(1, true)", "P(1)"));
}

#[test]
fn call_modes_exclusive_loans_and_reborrowing() {
    let program = |stmt: &str| {
        format!(
            r#"
        mutable type P {{
            mut int X;
            mut void Copy(P other) {{ this.X = other.X; }}
        }}
        mutable type Box {{ mut P Value; mut P Other; }}
        void Pair(mut P a, mut P b) {{ a.X += b.X; }}
        void Put(mut P a, P b) {{ a.Copy(b); }}
        void ReadThenWrite(P a, mut P b) {{ b.X = a.X; }}
        void Inspect(Box a, mut P b) {{ b.X = a.Value.X; }}
        void Forward(mut P a, mut P b) {{ Pair(mut a, mut b); }}
        int Main() {{
            var p = P(1); var q = P(2); var box = Box(P(3), P(4));
            {stmt}
            return p.X;
        }}
    "#
        )
    };
    accepted(&program("Forward(mut p, mut q); Put(mut q, p); p.Copy(q);"));
    // v0.2 rejected field arguments with E0206 even for disjoint paths.
    accepted(&program("Put(mut box.Value, p);"));
    accepted(&program("ReadThenWrite(box.Value, mut box.Other);"));
    accepted(&program("Pair(mut box.Value, mut box.Other);"));
    rejected(&program("Put(mut box.Value, p);").replace("mut P Value;", "P Value;"));
    rejected(&program("Put(mut box.Value, p);").replace("var box", "let box"));
    let conflict = |stmt: &str| {
        let source = program(stmt);
        let d = rejected(&source);
        assert_eq!(d["code"], "E0204", "{stmt}\n{d}");
        assert_eq!(d["related"][0]["reason"], "previous_borrow", "{stmt}\n{d}");
        (source, d)
    };
    for stmt in [
        "Pair(mut p, mut p);",
        "Put(mut p, p);",
        "ReadThenWrite(p, mut p);",
        "p.Copy(p);",
        "Pair(mut box.Value, mut box.Value);",
        "Put(mut box.Value, box.Value);",
        "ReadThenWrite(box.Value, mut box.Value);",
    ] {
        conflict(stmt);
    }
    let (source, d) = conflict("Inspect(box, mut box.Value);");
    assert_eq!(span_text(&source, &d["related"][0]), "box");
    assert_eq!(span_text(&source, &d["primary"]), "box.Value");
    let paths = d["paths"].as_array().unwrap();
    assert_eq!(paths.len(), 2);
    for (path, mode, name) in [
        (&paths[0], "read", "box"),
        (&paths[1], "write", "box.Value"),
    ] {
        assert_eq!(path["mode"], mode);
        assert_eq!(path["path"], name);
        assert_eq!(span_text(&source, &path["site"]), name);
    }
    for stmt in ["Put(p, q);", "Put(mut p, mut q);", "Put(mut P(1), p);"] {
        rejected(&program(stmt));
    }
    rejected(&program("").replace("a.X += b.X;", "a = P(1);"));
    rejected(&program("").replace("a.Copy(b);", "b.X = 3;"));
}

#[test]
fn builder_moves_distinguish_live_paths_and_report_the_transfer_site() {
    let program = |stmt: &str| {
        format!(
            r#"
        string Finish(move StringBuilder b) {{ return string.From(move b); }}
        void Use(bool consume) {{
            var builder = StringBuilder();
            {stmt}
            builder.Append("!");
        }}
        int Main() {{ Use(true); return 0; }}
    "#
        )
    };
    accepted(&program("if (consume) { Finish(move builder); return; }"));
    for transfer in [
        "Finish(move builder);",
        "if (consume) { Finish(move builder); }",
        "while (consume) { Finish(move builder); }",
    ] {
        let source = program(transfer);
        let result = Case::new("move", &source).json("check", &[], 1);
        let use_at = source.find("builder.Append").unwrap();
        let moved = source.find("move builder").unwrap() + "move ".len();
        let identifies = |span: &Value, pos: usize| {
            span["start"].as_u64().unwrap() as usize <= pos
                && span["end"].as_u64().unwrap() as usize >= pos + "builder".len()
        };
        assert!(
            result["diagnostics"].as_array().unwrap().iter().any(|d| {
                identifies(&d["primary"], use_at)
                    && d["related"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .any(|r| identifies(r, moved))
            }),
            "{result}"
        );
    }
    for stmt in [
        "let alias = builder;",
        "Finish(builder);",
        "string.From(builder);",
    ] {
        rejected(&program(stmt));
    }
    rejected("void Take(move int i) {} int Main() { return 0; }");
    rejected("mutable type P { StringBuilder B; } int Main() { return 0; }");
}

#[test]
fn string_operations_expose_utf8_units() {
    let program = |expr: &str| format!(r#"int Main() {{ let s = "A中👩‍💻"; return {expr}; }}"#);
    accepted(&program("s.ByteLength + s.RuneCount()"));
    for expr in ["s.Length", "s[0]", "s[0..1]"] {
        let source = program(expr);
        let result = Case::new("units", &source).json("check", &[], 1);
        let d = &result["diagnostics"][0];
        if expr.contains('[') {
            assert_eq!(d["code"], "E0008", "{result}");
            assert_eq!(span_text(&source, &d["primary"]), "[");
            assert_eq!(d["primary"]["start"], source.find('[').unwrap());
        }
        let help = format!("{} {}", d["message"], d["suggestions"]);
        assert!(
            help.contains("ByteLength") && help.contains("RuneCount"),
            "{d}"
        );
    }
}

#[test]
fn shared_permissions_are_monotone_and_nullable_views_are_readonly() {
    let program = |stmt: &str| {
        format!(
            r#"
        mutable type Node {{ mut int Id; mut Shared<Node>? Next; }}
        int Main() {{
            var writer = shared Node(1, null);
            let reader = writer;
            var alias = reader;
            {stmt}
            return reader.Id;
        }}
    "#
        )
    };
    accepted(&program(
        "writer.Next = writer; if (let n = reader.Next) { return n.Id; }",
    ));
    accepted(&program("var edit = writer; edit.Id = 2; alias = writer;"));
    let indirect = program("alias.Id = 2;");
    let d = rejected(&indirect);
    assert_eq!(span_text(&indirect, &d["related"][0]), "reader");
    assert_eq!(d["related"][0]["start"], indirect.find("reader").unwrap());
    for stmt in [
        "reader.Id = 2;",
        "alias = writer; alias.Id = 2;",
        "writer = reader;",
        "writer.Next = reader;",
        "writer.Next = alias;",
        "let n = writer.Next.Id;",
        "if (let n = writer.Next) { n.Id = 2; }",
        "let n = Node(1, null);",
        "let n = shared Node(1, reader);",
    ] {
        rejected(&program(stmt));
    }
}

#[test]
fn shared_handles_stay_in_locals_and_direct_shared_fields() {
    for source in [
        "type P { int X; } int Main() { let p = shared P(1); return 0; }",
        "mutable type P { int X; } type T { Shared<P> F; } int Main() { return 0; }",
        "mutable type N { Shared<N>? Next; } mutable type T { N Item; } int Main() { return 0; }",
        "mutable type N { Shared<N>? Next; } void F(N n) {} int Main() { return 0; }",
        "mutable type P { int X; } void F(Shared<P> p) {} int Main() { return 0; }",
        "mutable type P { int X; } Shared<P> F() { return shared P(1); } int Main() { return 0; }",
        "mutable type P { int X; void F() {} } int Main() { var p = shared P(1); p.F(); return 0; }",
        "mutable type P { int X; } void F(mut P p) {} int Main() { var p = shared P(1); F(mut p); return 0; }",
        "int Main() { let p = shared StringBuilder(); return 0; }",
    ] {
        rejected(source);
    }
}
