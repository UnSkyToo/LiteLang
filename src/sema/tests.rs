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

fn check_error(source: &str, code: &str) -> Diagnostic {
    let errors = crate::check(source, true).unwrap_err();
    errors
        .iter()
        .find(|d| d.code == code)
        .unwrap_or_else(|| panic!("{source}\n{errors:?}"))
        .clone()
}

#[test]
fn structural_proofs_use_all_fields_and_the_current_generic_scope() {
    let src = "key type Id { int N; }
        type Record<T> { T Hidden; }
        key enum Node<T> where T : Key { Empty, Value(T?) }
        bool Equal<T>(Record<T> a, Record<T> b) where T : Equatable { return a == b; }
        bool Eq<T>(T a, T b) where T : Key { return a == b; }
        int Main() { return 0; }";
    let checked = crate::check(src, true).unwrap();
    let id = Ty::Named("Id".into());
    let record = |t| Ty::applied("Record", vec![t]);
    let node = Ty::applied("Node", vec![id.clone()]);
    for (ty, expected) in [
        (Ty::Option(Box::new(node)), (true, true)),
        (record(id), (true, false)),
        (record(Ty::List(Box::new(Ty::Int))), (false, false)),
        (Ty::applied("Set", vec![Ty::Int]), (false, false)),
    ] {
        assert_eq!(capabilities(&checked.program, &ty), expected, "{ty}");
    }
    let error = check_error(&src.replace(" where T : Equatable", ""), "E1501");
    assert!(
        error
            .related
            .iter()
            .any(|(_, role)| role == "capability_dependency")
    );
    check_error(
        &src.replace("where T : Key { Empty", "where T : Equatable { Empty"),
        "E1501",
    );
}

#[test]
fn deep_nominal_comparisons_share_repeated_field_proofs() {
    let mut src = String::from("type T0 { int N; }");
    for i in 1..=256 {
        let previous = i - 1;
        src.push_str(&format!(
            "type T{i} {{ T{previous} Left; T{previous} Right; }}"
        ));
    }
    src.push_str("bool Same(T256 a,T256 b){return a == b;} int Main(){return 0;}");
    run(&src).unwrap();
    reject(&src.replace("int N;", "List<int> N;"), "E1501");
}

#[test]
fn optional_method_results_use_the_owners_type_arguments() {
    let src = "type Holder<T> { T Value; T Get() { return this.Value; } }
      int? Get<borrow T>(T input, Holder<int>? h) { return h?.Get(); }
      int Main() { return Get(1,Some(Holder<int>(42))) ?? 0; }";
    crate::check(src, true).unwrap();
}

#[test]
fn bounds_are_checked_under_wrappers_and_at_inferred_and_explicit_calls() {
    let defs = "type Plain { int Value; }
        type Cell<T> where T : Key { T Item; }
        enum Tag<T> where T : Key { Empty }
        void Accept<T>(T item) where T : Key {}";
    for bad in [
        "void F(List<Cell<Plain>> xs) {}",
        "void F<T>(Dictionary<T,int> xs) where T : Equatable {}",
        "void F<T>(T x) { Accept(x); }",
        "void F() { Accept<Plain>(Plain(1)); }",
        "void F() { let x = Tag<Plain>.Empty; }",
        "void F() { let x = Cell<Plain>(Plain(1)); }",
        "void F() { let x = Set<Plain>(); }",
        "void F() { let x = List<Set<Plain>>(); }",
    ] {
        check_error(&format!("{defs} {bad} int Main() {{ return 0; }}"), "E1501");
    }
}

#[test]
fn contracts_do_not_turn_into_values_or_ordinary_call_edges() {
    let src = "interface A { int Read(int i); }
        interface B { int Read(int n); }
        type Reader : A, B { pub int Read(int x) { return x; } }
        int Invoke<T>(T obj) where T : A, B { return obj.Read(42); }
        int Main() { return Invoke(Reader()); }";
    let checked = crate::check(src, true).unwrap();
    let facts = &checked.facts;
    let start = src.find("obj.Read(42)").unwrap();
    let site = Span::new(start, start + "obj.Read(42)".len());
    let call = &facts.dispatch[&site];
    assert_eq!(call.receiver, Ty::Param("T".into()));
    assert_eq!(call.interface, "A");
    assert_eq!(call.method, "Read");
    assert!(!facts.calls.contains_key("Invoke"));
    assert_eq!(facts.calls["Main"][0].0, "Invoke");
    for invalid in [
        src.replace(" : A, B { pub", " { pub"),
        src.replace("int Read(int n);", "int Read(mut int n);"),
        src.replace("where T : A, B", "where T : A where T : B"),
        src.replace("where T : A, B", "where U : A, B"),
        src.replace("where T : A, B", "where T : Reader"),
        src.replace("T obj", "A obj"),
        src.replace("T obj", "List<A> obj"),
    ] {
        check_error(&invalid, "E1502");
    }
}

#[test]
fn borrow_restrictions_hold_in_unused_bodies_and_through_reborrows() {
    let defs = "void Read<borrow U>(U x) {}
        void Save<U>(U x) {}
        void Forward<borrow S>(S item) { Read<S>(item); }
        int Main() { Forward(42); return 0; }";
    crate::check(defs, true).unwrap();
    for bad in [
        "let copy = item;",
        "Save(item);",
        "Save<S>(item);",
        "let saved = Some(item);",
        "let saved = [item];",
        "let x = { yield item; };",
        "let x = List<S>();",
        "Read<List<S>>([]);",
        "let r = move item;",
    ] {
        let source = defs.replace("Read<S>(item);", bad);
        let d = check_error(&source, "E1503");
        assert!(
            d.related
                .iter()
                .any(|(s, _)| &source[s.start..s.end] == "borrow S"),
            "{d:?}"
        );
    }
    check_error(&defs.replace("S item", "List<S> item"), "E1503");
    check_error(&defs.replace("S item", "move S item"), "E1503");
}

#[test]
fn ignored_bindings_do_not_define_a_readable_name() {
    let src = "void F(int _, int _) { let _ = 1; foreach (let _ in [2]) { let _ = 3; } }
        int Main() { F(0,0); return 0; }";
    run(src).unwrap();
    reject(&src.replace("let _ = 3;", "let x = _;"), "E0103");
}

#[test]
fn repeated_members_and_locals_always_refer_to_the_first_declaration() {
    for src in [
        "type Holder { void Set() {} int Set; int Set; } int Main(){return 0;}",
        "int Main(){let x=1; let x=2; let x=3; return x;}",
        "void F(int x, int x, int x){} int Main(){return 0;}",
        "interface I { int Get(); int Get(); int Get(); } int Main(){return 0;}",
    ] {
        let errors = run(src).unwrap_err();
        assert_eq!(errors.len(), 2, "{errors:?}");
        assert_eq!(errors[0].related[0], errors[1].related[0]);
        assert!(
            errors
                .iter()
                .all(|e| e.code == "E0101" && e.related[0].0.start < e.primary.start)
        );
    }
}

#[test]
fn module_identity_grants_private_access_only_within_the_same_module() {
    let mut p = parse("type Entry { int Key; int Get(){return this.Key;} }").unwrap();
    p.functions = crate::parser::parse_file("int Main(){let e=Entry(1);return e.Get()+e.Key;}", 1)
        .unwrap()
        .functions;
    assert_eq!(
        check(&p)
            .unwrap_err()
            .iter()
            .filter(|e| e.code == "E0604")
            .count(),
        3
    );
    p.modules.insert(0, "core".into());
    p.modules.insert(1, "core".into());
    check(&p).unwrap();
    p.modules.insert(1, "other".into());
    assert_eq!(
        check(&p)
            .unwrap_err()
            .iter()
            .filter(|e| e.code == "E0604")
            .count(),
        3
    );
}

#[test]
fn owner_and_function_arguments_survive_inference_and_optional_chains() {
    let src = "type Box<T> { T Item; T Read() { return this.Item; } }
        T Pick<T>(T? x, List<T> xs, T y) { return x ?? xs.TryGet(0) ?? y; }
        T Test<T>(Box<T> x) { return Pick(None, [], x.Read()); }
        int Main() {
            let x = Box<int>(b'A');
            return Some(x)?.Read() ?? Test(x);
        }";
    let facts = crate::check(src, true).unwrap().facts;
    let site = |s: &str| {
        let start = src.find(s).unwrap();
        Span::new(start, start + s.len())
    };
    let t = Ty::Param("T".into());
    assert_eq!(facts.type_args[&site("x.Read()")], std::slice::from_ref(&t));
    assert_eq!(
        facts.type_args[&site("Pick(None, [], x.Read())")],
        std::slice::from_ref(&t)
    );
    assert_eq!(facts.types[&site("None")], Ty::Option(Box::new(t.clone())));
    assert_eq!(facts.types[&site("[]")], Ty::List(Box::new(t)));
    assert_eq!(facts.type_args[&site("Some(x)?.Read()")], [Ty::Int]);
    assert_eq!(facts.type_args[&site("Test(x)")], [Ty::Int]);
    assert_eq!(facts.types[&site("b'A'")], Ty::Byte);
    assert_eq!(facts.calls["Test"].len(), 2);
    assert_eq!(facts.calls["Main"].len(), 2);
}

#[test]
fn generic_failures_substitute_before_mapping_payloads() {
    let src = "enum Fault<T> { Bad(T) }
        enum Outer<U> { Wrapped(Fault<U>) }
        T Read<T>(T x) throws Fault<T> { throw Fault<T>.Bad(x); }
        int Run() throws Outer<int> { return Read(2)?(Outer.Wrapped); }
        int Main() { return match (Run()) { Ok(x) => x, Err(_) => 1 }; }";
    let facts = crate::check(src, true).unwrap().facts;
    let start = src.find("Read(2)").unwrap();
    assert_eq!(
        facts.throws[&Span::new(start, start + 7)],
        Ty::applied("Fault", vec![Ty::Int])
    );
    let errors = crate::check(&src.replace("Outer<int>", "Outer<bool>"), true).unwrap_err();
    let d = errors.iter().find(|d| d.code == "E0803").unwrap();
    assert_eq!(d.expected_type.as_deref(), Some("Fault<bool>"));
    assert_eq!(d.actual_type.as_deref(), Some("Fault<int>"));
}

#[test]
fn ordinary_arguments_infer_without_replaying_moves_or_losing_loans() {
    let src = "unique type Ticket { int Id; }
        int Take(move Ticket t) { return t.Id; }
        T Pick<T>(T? x, T y) { return x ?? y; }
        T With<T>(Ticket x, T y) { return y; }
        int Main() { let t = Ticket(1); return Pick(None, Take(move t)); }";
    let facts = crate::check(src, true).unwrap().facts;
    assert_eq!(facts.calls["Main"].len(), 2);
    let errors = crate::check(&src.replace("Pick(None,", "With(t,"), true).unwrap_err();
    assert!(errors.iter().any(|d| d.code == "E0204"), "{errors:?}");
}

#[test]
fn conditional_access_checks_both_branches_but_tracks_only_possible_moves() {
    let src = "unique type Ticket { int Id; }
        type Item { int Read(int n) { return n; } }
        int Take(move Ticket t) { return t.Id; }
        int Test(Item? x) {
            let t = Ticket(1);
            let n = Option<Item>.None?.Read(Take(move t)) ?? 0;
            let m = Some(n) ?? Take(move t);
            return m + t.Id;
        }
        int Main() { return Test(None); }";
    run(src).unwrap();
    reject(&src.replace("Option<Item>.None", "x"), "E0205");
    reject(&src.replace("Some(n)", "Option<int>.None"), "E0205");
    reject(&src.replace("Take(move t))", "true)"), "E0104");
}

#[test]
fn ordinary_layout_cycles_through_wrappers_are_rejected() {
    for ty in ["List<Node>", "Node?", "List<Option<Node>>", "Wrapper<Node>"] {
        let src = format!(
            "type Wrapper<T> {{ T Item; }} type Node {{ {ty} Value; }} int Main() {{return 0;}}"
        );
        let errors = crate::check(&src, true).unwrap_err();
        assert!(errors.iter().any(|d| d.code == "E1003"), "{errors:?}");
    }
}

#[test]
fn materialization_has_a_budget_even_outside_the_native_roots() {
    let mut src = String::from(
        "type Pair<T,U> { T X; U Y; }
        Pair<T,T> Twice<T>(T x) { return Pair<T,T>(x,x); }
        int Main() { return 0; } void Unused() { let a0 = 1;",
    );
    for i in 1..=14 {
        src.push_str(&format!("let a{i} = Twice(a{});", i - 1));
    }
    src.push('}');
    let errors = crate::check(&src, true).unwrap_err();
    let d = errors.iter().find(|d| d.code == "E1003").unwrap();
    assert_eq!(&src[d.primary.start..d.primary.end], "Twice(a13)");
}

#[test]
fn invalid_operands_never_produce_an_automatic_legacy_access_edit() {
    let src = "enum E { Bad } type Item { int Size; }
        Item Read(int n, int m) throws E { return Item(n+m); }
        int Run() throws E { return Read(1, 2)?.Size; }
        int Main() { return 0; }";
    for damaged in [
        "Read(1, )?.Size",
        "Read(true, 2)?.Size",
        "Read(1, 2)?.Missing",
    ] {
        let errors = crate::check(&src.replace("Read(1, 2)?.Size", damaged), true).unwrap_err();
        assert!(
            errors
                .iter()
                .all(|d| d.code != "E1102" || d.fixes.is_empty()),
            "{errors:?}"
        );
    }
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
    run("int Main(){let n=1; {var inner=n; inner+=2;} return n;}").unwrap();
    reject("int Main(){let n=1; {var n=n; n+=2;} return n;}", "E1401");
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
    run(&prog("Hit(mut t.b);")).unwrap();
    let d = reject(&prog("Hit(mut t.a);"), "E0202");
    assert_eq!(d.related[0].1, "readonly_field");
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
    reject(
        &build("while(c){let b=StringBuilder(); Take(move b);} Add(mut b);"),
        "E1401",
    );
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
        "while(c){let inner=StringBuilder(); Take(move inner);} Add(mut b);",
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

#[test]
fn enum_patterns_and_multiple_omissions_use_declaration_order() {
    let source = "enum Step { Z, A(byte), Q, End } int Main(){
        match(Step.Z){ Step.A(_) => {} }
        return match(Step.End){ Step.End => 0 };
    }";
    let errors = run(source).unwrap_err();
    assert_eq!(errors.len(), 2);
    assert_eq!(errors[0].missing_variants, ["Z", "Q", "End"]);
    assert_eq!(errors[1].missing_variants, ["Z", "A", "Q"]);
    for d in errors {
        assert_eq!(d.code, "E0701");
        for ((span, _), name) in d.related.iter().zip(&d.missing_variants) {
            assert_eq!(&source[span.start..span.end], name);
        }
    }
    reject("enum K{A,B} int Main(){K.A=K.B;return 0;}", "E0202");
    reject(
        "enum K{A,B} void Change(mut K k){} int Main(){Change(mut K.A);return 0;}",
        "E0206",
    );
    reject(
        "enum K{A} int Main(){let k=K.A;let v=k.A;return 0;}",
        "E0108",
    );
    reject(
        "enum K{A} int Main(){let x=K.A with {X=1};return 0;}",
        "E0108",
    );
}

#[test]
fn error_candidates_and_success_facts_are_independent() {
    let source = "enum E{Bad} enum Outer{Source(E),Unused,Config(E)}
        type Reader{byte Get() throws E {throw E.Bad;}}
        int Load(Reader r) throws Outer {return r.Get()?(Outer.Source);}
        int Main(){ print(\"start\"); return match(Load(Reader())){ Ok(n)=>n, Err(_)=>1 }; }";
    let facts = run(source).unwrap();
    let site = |token: &str| {
        let i = source.find(token).unwrap();
        Span::new(i, i + token.len())
    };
    assert_eq!(facts.throws.len(), 2);
    assert_eq!(facts.throws[&site("r.Get()")], Ty::Named("E".into()));
    assert_eq!(
        facts.throws[&site("Load(Reader())")],
        Ty::Named("Outer".into())
    );
    assert_eq!(facts.types[&site("r.Get()")], Ty::Byte);
    assert_eq!(facts.types[&site("r.Get()?(Outer.Source)")], Ty::Byte);
    assert_eq!(facts.calls["Load"][0].0, "Reader.Get");
    assert_eq!(facts.io["Main"], ["stdout"]);
    let d = reject(&source.replace("?(Outer.Source)", "?"), "E0802");
    assert_eq!(d.expected_type.as_deref(), Some("Outer"));
    assert_eq!(d.actual_type.as_deref(), Some("E"));
    assert_eq!(
        d.candidates,
        [
            ("Outer.Source".into(), site("Source")),
            ("Outer.Config".into(), site("Config"))
        ]
    );
    assert!(d.related.iter().any(|(at, _)| *at == site("Get")));
    reject(&source.replace("?(Outer.Source)", ""), "E0801");
    reject(
        &source.replace("?(Outer.Source)", "?(Outer.Unused)"),
        "E0803",
    );
}

#[test]
fn handling_only_applies_to_the_immediately_matched_or_propagated_call() {
    let source = "enum E{Bad} enum K{A} K Get() throws E{return K.A;}
       K Id(K k) throws E{return k;} int Main(){return 0;}";
    for stmt in [
        "match(Get()){ K.A => {} }",
        "match(Id(Get())){ Ok(_) => {} Err(_)=>{} }",
        "let x=Id(Get())?;",
        "let x={ yield Get(); };",
        "var k=K.A; k=Get();",
    ] {
        let errors = run(&format!("{source} void F() throws E{{{stmt}}}")).unwrap_err();
        assert_eq!(errors.len(), 1, "{stmt}: {errors:?}");
        assert_eq!(errors[0].code, "E0801");
    }
    run(&format!(
        "{source} void F() throws E{{match(Get()?){{ K.A => {{}} }} }}"
    ))
    .unwrap();
}

#[test]
fn yield_and_failure_edges_do_not_rejoin_terminated_paths() {
    let prefix = "enum E{Bad} enum K{A,B} void Take(move StringBuilder b) throws E{}
        int Main(){return 0;} void F(K k,bool run) throws E{var b=StringBuilder();";
    let f = |stmt: &str| format!(r#"{prefix} {stmt} b.Append("ok");}}"#);
    run(&f(
        "let n={match(k){ K.A=>{Take(move b)?;throw E.Bad;} K.B=>{yield 1;} }};",
    ))
    .unwrap();
    run(&f(
        "let n={while(run){Take(move b)?; b=StringBuilder();} yield 1;};",
    ))
    .unwrap();
    run(&f(
        "match(Take(move b)){Ok=>{b=StringBuilder();} Err(e)=>{throw e;}}",
    ))
    .unwrap();
    for stmt in [
        "let n={match(k){ K.A=>{Take(move b)?;yield 1;} K.B=>{yield 2;} }};",
        "let n={while(run){Take(move b)?;} yield 1;};",
        "match(Take(move b)){Ok=>{b=StringBuilder();} Err(_)=>{}}",
        "while(run){let n={Take(move b)?;yield 1;};}",
    ] {
        assert_eq!(reject(&f(stmt), "E0205").related[0].1, "moved_here");
    }
    for stmt in [
        "if(false){yield 0;} return;",
        "while(true){} yield 0;",
        "throw E.Bad; yield 1;",
    ] {
        reject(&f(&format!("let n={{{stmt}}};")), "E0704");
    }
}

#[test]
fn outer_loans_survive_assignments_in_block_arguments() {
    let src = |stmt: &str| {
        format!(
            "mutable type T{{mut int X;mut void Set(int n){{}}}}
        void Read(T t,int n){{}} void Write(mut T t,int n){{}}
        int Main(){{var t=T(0); {stmt} return 0;}}"
        )
    };
    for call in ["Read(t,", "Write(mut t,", "t.Set("] {
        for assign in ["t=T(1);", "t.X+=1;", "t.X=2;"] {
            let d = reject(&src(&format!("{call}{{{assign}yield 2;}});")), "E0204");
            assert_eq!(d.related[0].1, "previous_borrow");
        }
    }
    run(&src(
        "Read(t,{var inner=T(1); inner.X=2;yield inner.X;}); t.X=3;",
    ))
    .unwrap();
    reject(
        &src("Read(t,{var t=T(1); t.X=2;yield t.X;}); t.X=3;"),
        "E1401",
    );
    reject(
        &main_with(r#"var b=StringBuilder(); b.Append({b=StringBuilder();yield "a";});"#),
        "E0204",
    );
}

#[test]
fn views_track_shortest_lived_source_through_aliases_and_matches() {
    let source = r#"enum Text{Item(string),Empty}
        bool IsA(StringView s){return s.Equals("a");}
        bool F(Text t,string s){
            let x=match(t){Text.Item(word)=>word.ViewBytes(0,1), Text.Empty=>s.ViewBytes(0,1)};
            return IsA(x);
        }
        int Main(){return 0;}"#;
    let d = reject(source, "E0902");
    assert!(
        d.related
            .iter()
            .any(|(at, _)| &source[at.start..at.end] == "word")
    );
    run(&source.replace("word.ViewBytes", "s.ViewBytes")).unwrap();
    let source = r#"bool F(string s,bool f){
        let x={let t=s+"!";let v={if(f){yield s.ViewBytes(0,1);}yield t.ViewBytes(0,1);};
              let alias=v;yield alias;};return x.Equals("a");} int Main(){return 0;}"#;
    let errors = run(source).unwrap_err();
    assert_eq!(errors.len(), 1);
    assert_eq!(errors[0].code, "E0902");
    assert!(
        errors[0]
            .related
            .iter()
            .any(|(at, _)| &source[at.start..at.end] == "t.ViewBytes(0,1)")
    );
    reject(&source.replace("F(string s", "F(mut string s"), "E0901");
}

#[test]
fn view_indices_are_relative_and_known_partial_ranges_are_checked() {
    let f = |stmt: &str| {
        main_with(&format!(
            r#"let s="A中💡";let v=s.ViewBytes(1,4);let w=v; {stmt}"#
        ))
    };
    run(&f(
        "w.ByteAt(2); w.CharAtByte(0); s.IsBoundary(-1); s.IsBoundary(99);",
    ))
    .unwrap();
    for stmt in [
        r#"let label=$"A{'中'}{true}"; label.CharAtByte(2);"#,
        "w.CharAtByte(1);",
        "w.ByteAt(w.ByteLength);",
        "w.ToOwned().ByteAt(3);",
        "s.SliceBytes(1,4).CharAtByte(2);",
        "s.ByteAt('💡'.Utf8Length+4);",
        "s.ViewBytes(0,1+1);",
        "var i=0; s.ViewBytes(i,2);",
        "var i=0; s.SliceBytes(-1,i);",
    ] {
        reject(&f(stmt), "E0903");
    }
    for access in [
        "s.ViewBytes(1,3).ByteAt(2);",
        "s.SliceBytes(2,5).ByteAt(3);",
        "s.ViewBytes(0,0).CharAtByte(0);",
    ] {
        reject(
            &format!("void Test(string s){{{access}}} int Main(){{return 0;}}"),
            "E0903",
        );
    }
}

#[test]
fn checked_conversion_builtins_keep_call_spans_and_original_types() {
    let source = "byte B(int n) throws ByteError{return byte.FromInt(n)?;}
        int Main(){ return match(char.FromInt(42)){ Ok(c)=>c.ToInt(), Err(e)=>e.Value }; }";
    let mut program = parse(source).unwrap();
    crate::project::add_builtins(&mut program);
    let facts = check(&program).unwrap();
    for (text, ty, error) in [
        ("byte.FromInt(n)", Ty::Byte, "ByteError"),
        ("char.FromInt(42)", Ty::Char, "ScalarError"),
    ] {
        let at = source.find(text).unwrap();
        let span = Span::new(at, at + text.len());
        assert_eq!(facts.types[&span], ty);
        assert_eq!(facts.throws[&span], Ty::Named(error.into()));
    }
}

#[test]
fn builder_results_can_initialize_but_cannot_copy_an_existing_owner() {
    let source = r#"enum K { A,B }
        int Main(){
            var b=match(K.A){ K.A=>{yield StringBuilder();}, K.B=>StringBuilder() };
            b.Append("a");
            print(string.From(move b));
            b={yield StringBuilder();};
            b.Append("b");
            return 0;
        }"#;
    run(source).unwrap();
    reject(
        &main_with("var b=StringBuilder();let copy={yield b;};"),
        "E0203",
    );
    reject(
        "enum K{A} int Main(){var b=StringBuilder();let copy=match(K.A){K.A=>b};return 0;}",
        "E0203",
    );
}
