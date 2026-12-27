use super::*;
use crate::parser::parse;

fn run(source: &str) -> Result<Facts, Vec<Diagnostic>> {
    check(&parse(source).unwrap_or_else(|e| panic!("{source}\n{e:?}")))
}

fn reject(source: &str, code: &str) -> Diagnostic {
    let errors = run(source).unwrap_err();
    errors
        .iter()
        .find(|e| e.code == code)
        .unwrap_or_else(|| panic!("{source}\nexpected {code}, got {errors:?}"))
        .clone()
}

fn main_with(body: &str) -> String {
    format!("int Main() {{ {body} return 0; }}")
}

#[test]
fn declarations_and_returns() {
    for (src, code) in [
        ("void F(){}", "E0102"),
        ("bool Main(){return false;}", "E0102"),
        ("int Main(int n){return n;}", "E0102"),
        ("int Main(){return 1;} int Main(){return 2;}", "E0101"),
        ("void print(int n){} int Main(){return 0;}", "E0101"),
        ("type A {int x; void x(){}} int Main(){return 0;}", "E0101"),
        ("void F(int x){let x=0;} int Main(){return 0;}", "E0101"),
        ("int Main(){let print=0; return 0;}", "E0101"),
        ("int Main(){return unknown;}", "E0103"),
        ("int Main(){return true;}", "E0104"),
        ("int Main(){if (1){return 0;} return 1;}", "E0104"),
        (
            "int F(bool b){if (b){return 1;}} int Main(){return 0;}",
            "E0107",
        ),
        ("int Main(){return;}", "E0107"),
        (
            "int Add(int a,int b){return a+b;} int Main(){return Add(1);}",
            "E0109",
        ),
    ] {
        reject(src, code);
    }
    run("int Main(){return F(true);} int F(bool b){if(b){return 1;}else{while(true){}}}").unwrap();
    run("int Main(){let n=1; {var n=n; n+=2;} return n;}").unwrap();
}

#[test]
fn deep_immutability_and_layout_cycles() {
    let d = reject(
        "type S{T t;} type T{M m;} mutable type M{} int Main(){return 0;}",
        "E0106",
    );
    assert!(d.message.contains("S.t → T.m → M"));
    let d = reject("type S{T t;} type T{S s;} int Main(){return 0;}", "E0105");
    assert!(d.message.contains("S.t → T.s → S"));
    reject("type S{mut int x;} int Main(){return 0;}", "E0202");
    reject("type S{mut void F(){}} int Main(){return 0;}", "E0202");
    reject(
        "mutable type S{StringBuilder b;} int Main(){return 0;}",
        "E0203",
    );
}

#[test]
fn facts_include_places_and_direct_edges_only() {
    let src = "mutable type P{mut int x; mut void F(){this.x+=G();}} \
        int G(){return 0;} int Id(int i){return i;} \
        int Main(){var p=P(0); p.F(); if(false){let q=shared P(0);} return Id(G());}";
    let facts = run(src).unwrap();
    let entries = |key: &str| {
        facts.calls[key]
            .iter()
            .map(|(n, _)| n.as_str())
            .collect::<Vec<_>>()
    };
    assert_eq!(entries("Main"), ["P.F", "Id", "G"]);
    assert_eq!(entries("P.F"), ["G"]);
    assert_eq!(facts.shared["Main"][0].0, "shared P");
    for (token, ty) in [
        ("this", Ty::Named("P".into())),
        ("this.x", Ty::Int),
        ("p.F()", Ty::Void),
        ("shared P(0)", Ty::Shared("P".into(), false)),
    ] {
        let offset = src.find(token).unwrap();
        assert_eq!(facts.types[&Span::new(offset, offset + token.len())], ty);
    }
}

#[test]
fn int_bounds_and_checked_constant_operations() {
    run("int Main(){let n=-2147483648; return n+2147483647;}").unwrap();
    for expr in [
        "2147483648",
        "-2147483649",
        "--2147483648",
        "2147483647+1",
        "-2147483648-1",
        "65536*65536",
        "-2147483648 / -1",
        "-2147483648 % -1",
        "(1+1)*1073741824",
    ] {
        reject(&format!("int Main(){{return {expr};}}"), "E0301");
    }
    reject("int Main(){let n=2-2; return 1/n;}", "E0302");
    reject("int Main(){var x=1; return x%(3-3);}", "E0302");
    run("int Main(){var x=2147483647; return x+1;}").unwrap();
}

#[test]
fn with_and_builtin_strings() {
    let point = |body: &str| {
        format!(
            "type P{{int x;}} {}",
            main_with(&format!("var p=P(0); {body}"))
        )
    };
    run(&point("let old=p; p=p with {x=1};")).unwrap();
    for (stmt, code) in [
        ("p.x=2;", "E0202"),
        ("p=p with {x=2,x=3};", "E0101"),
        ("p=p with {y=1};", "E0108"),
        ("p=p with {x=true};", "E0104"),
        ("let s=$\"{p}\";", "E0104"),
        ("p=P();", "E0109"),
    ] {
        reject(&point(stmt), code);
    }
    run(&main_with(
        r#"let s="A中👩‍💻"; print($"{s.ByteLength} {s.RuneCount()} {s=="A"}" + "!");"#,
    ))
    .unwrap();
    reject(&main_with(r#"var s=""; s.ByteLength=1;"#), "E0202");
    let d = reject(&main_with(r#"let s="".Length;"#), "E0108");
    assert_eq!(d.suggestions.len(), 2);
}

const PLAYER: &str =
    "mutable type Player {mut int hp; mut void Hit(int x){this.hp-=x;} int Get(){return this.hp;}}
    void Hit(mut Player p){p.Hit(1);} Player Copy(Player p){return p;}";

#[test]
fn readonly_diagnostic_uses_original_utf8_bytes() {
    let src = format!(
        "{PLAYER}\r\nint Main(){{ // 中文\r\nlet player=Player(100);\r\nHit(mut player);return 0;}}"
    );
    let errors = run(&src).unwrap_err();
    assert_eq!(errors.len(), 1);
    let d = &errors[0];
    assert_eq!(d.code, "E0201");
    let start = src.find("player").unwrap();
    let end = src.rfind("player").unwrap();
    assert_eq!(d.primary, Span::new(end, end + 6));
    assert_eq!(
        d.related,
        [(Span::new(start, start + 6), "readonly_binding".into())]
    );
    assert_eq!(d.suggestions[0].0, "allow_mutation");
    assert_eq!(d.suggestions[1].0, "copy_value");
}

#[test]
fn writable_paths_and_ordinary_copies() {
    let prog = |body: &str| {
        format!(
            "{PLAYER} mutable type Team{{Player a; mut Player b;}} {}",
            main_with(&format!("let p=Player(10); var t=Team(p,p); {body}"))
        )
    };
    run(&prog("var q=Copy(p); Hit(mut q); t.b.Hit(1); t.b.hp=0;")).unwrap();
    for stmt in ["p.Hit(1);", "t.a.Hit(1);", "t.a.hp=1;", "p=Player(2);"] {
        reject(&prog(stmt), "E0202");
    }
    reject(&prog("Hit(mut t.b);"), "E0206");
    reject(&prog("Hit(p);"), "E0206");
    let d = reject(
        &(PLAYER.replace("mut void Hit", "void Hit") + " int Main(){return 0;}"),
        "E0202",
    );
    assert_eq!(d.related[0].1, "readonly_receiver");
    let d = reject(&prog("t.a.hp=1;"), "E0202");
    assert_eq!(d.related[0].1, "readonly_field");
    reject(
        &format!("{PLAYER} void F(mut Player p){{p=Player(1);}} int Main(){{return 0;}}"),
        "E0202",
    );
}

#[test]
fn receiver_and_nested_argument_loans_end_at_return() {
    let prog = |body: &str| {
        format!(
            "{PLAYER}
        int Change(mut Player p){{Hit(mut p); return 0;}}
        void Both(Player x, mut Player y){{}}
        void Two(mut Player x, mut Player y){{}}
        void Use(Player x, int y){{}}
        void Reverse(mut Player x, int y){{}}
        {}",
            main_with(&format!("var p=Player(1); var q=p; {body}"))
        )
    };
    for stmt in [
        "Both(p,mut p);",
        "Two(mut p,mut p);",
        "Use(p,Change(mut p));",
        "Reverse(mut p,p.Get());",
        "p.Hit(p.hp);",
        "p.Hit(Change(mut p));",
    ] {
        let d = reject(&prog(stmt), "E0204");
        assert_eq!(d.related[0].1, "previous_borrow");
    }
    run(&prog(
        "Both(p,mut q); Hit(mut p); p.Hit(q.Get()); Reverse(mut q,Change(mut p));",
    ))
    .unwrap();
    reject(
        "mutable type P{mut void F(P p){} mut void G(){this.F(this);}} int Main(){return 0;}",
        "E0204",
    );
    run("mutable type P{mut void F(){H(mut this);}} void H(mut P p){} int Main(){return 0;}")
        .unwrap();
}

const BUILDER: &str = "bool Take(move StringBuilder b){print(string.From(move b)); return true;}
    void Add(mut StringBuilder b){b.Append(\"!\");} int Main(){return 0;}";
fn build(body: &str) -> String {
    format!("{BUILDER} void F(bool c){{var b=StringBuilder(); {body}}}")
}

#[test]
fn builder_ownership_and_branch_merges() {
    run(&build(
        "Add(mut b); if(c){Take(move b);return;} Add(mut b);",
    ))
    .unwrap();
    run(&build(
        "if(c){Take(move b);} b=StringBuilder(); Take(move b);",
    ))
    .unwrap();
    run(&build("false && Take(move b); Take(move b);")).unwrap();
    for stmt in [
        "Take(move b);",
        "if(c){Take(move b);}",
        "c && Take(move b);",
        "c || Take(move b);",
    ] {
        let src = build(&format!("{stmt} Add(mut b);"));
        let d = reject(&src, "E0205");
        assert_eq!(d.primary.start, src.rfind("b);").unwrap());
        assert_eq!(d.related[0].0.start, src.rfind("move b").unwrap() + 5);
    }
    reject(&build("let copy=b;"), "E0203");
    reject(&build("b=b;"), "E0203");
    reject(&build("b.Append(string.From(move b));"), "E0204");
    reject(
        &format!("{BUILDER} void Bad(mut StringBuilder b){{Take(move b);}}"),
        "E0203",
    );
    reject(
        "StringBuilder Bad(){return StringBuilder();} int Main(){return 0;}",
        "E0203",
    );
}

#[test]
fn short_circuit_correlates_move_with_the_only_returning_branch() {
    run(&build(
        "if(c && (Take(move b) || true)){return;} Add(mut b);",
    ))
    .unwrap();
    run(&build("if(c || (Take(move b) && false)){Add(mut b);}")).unwrap();
    reject(
        &build("if(c && Take(move b)){return;} Add(mut b);"),
        "E0205",
    );
    reject(&build("if(!(c || Take(move b))){Add(mut b);}"), "E0205");
}

#[test]
fn loop_back_edges_and_shadowing() {
    for stmt in [
        "while(c){Take(move b);}",
        "while(Take(move b)){}",
        "while(c){Add(mut b); if(c){Take(move b);}}",
        "while(c){while(c){Take(move b);} b=StringBuilder();}",
    ] {
        reject(&build(stmt), "E0205");
    }
    for stmt in [
        "while(c){Take(move b); b=StringBuilder();} Add(mut b);",
        "while(c){b=StringBuilder(); Take(move b);}",
        "while(c){Take(move b); return;} Add(mut b);",
        "while(c){let b=StringBuilder(); Take(move b);} Add(mut b);",
        "while(c){while(c){Add(mut b);} Take(move b); b=StringBuilder();}",
    ] {
        run(&build(stmt)).unwrap();
    }
}

const NODE: &str = "mutable type Node {mut int id; mut Shared<Node>? next;}";
#[test]
fn shared_only_layouts_nullable_views_and_permissions() {
    let prog = |body: &str| {
        format!(
            "{NODE} {}",
            main_with(&format!("var a=shared Node(1,null); {body}"))
        )
    };
    run(&prog("var b=shared Node(2,a); a.next=b; b.next=a; if(let n=a.next){let x=n.id;} if(a.next!=null){a.next=null;}")).unwrap();
    for (stmt, code) in [
        ("let b=Node(1,null);", "E0402"),
        ("a.next.id=0;", "E0403"),
        ("if(let n=a.next){n.id=0;}", "E0404"),
        ("if(let n=a){}", "E0403"),
        ("a=null;", "E0401"),
        ("let b=null;", "E0401"),
        ("null;", "E0401"),
        ("let b=a; var alias=b; alias.id=3;", "E0404"),
        ("let b=a; a=b;", "E0404"),
        ("let b=a; a.next=b;", "E0404"),
        ("let b=a; let c=shared Node(3,b);", "E0404"),
    ] {
        reject(&prog(stmt), code);
    }
    for decl in [
        "void F(Node n){}",
        "void F(Shared<Node> n){}",
        "mutable type Box{Node n;}",
    ] {
        reject(&format!("{NODE} {decl} int Main(){{return 0;}}"), "E0402");
    }
}

#[test]
fn shared_fields_do_not_restore_write_access() {
    let prog = |body: &str| {
        format!(
            "{NODE} mutable type Pair{{ Shared<Node> left; mut Shared<Node> right; }} {}",
            main_with(&format!(
                "var a=shared Node(1,null); let b=a; var p=shared Pair(b,a); {body}"
            ))
        )
    };
    run(&prog("p.right.id=3; var n=p.right; n.id=2;")).unwrap();
    for stmt in [
        "p.left.id=3;",
        "var q=p.left; q.id=3;",
        "p.right=p.left;",
        "let r=p; var q=r.right; q.id=3;",
        "var q=b; q=a; q.id=3;",
    ] {
        reject(&prog(stmt), "E0404");
    }
}

#[test]
fn shared_paths_cannot_bypass_borrow_rules() {
    let prog = |body: &str| {
        format!(
            "{PLAYER} mutable type Team{{mut Player p;}} {}",
            main_with(&format!("var t=shared Team(Player(1)); {body}"))
        )
    };
    run(&prog("t.p.hp=2; var p=t.p; Hit(mut p);")).unwrap();
    for stmt in ["t.p.Hit(1);", "Hit(mut t.p);", "t.p.Get();"] {
        reject(&prog(stmt), "E0405");
    }
    reject("type P{} int Main(){let s=shared P();return 0;}", "E0402");
}
