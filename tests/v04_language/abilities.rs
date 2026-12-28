use super::*;

pub(super) const CONSTRAINTS: &str = include_str!("constraints.lite");
pub(super) const REPORT: &str = include_str!("report.lite");
const IDS: &str = "
    pub key type Id { int Origin; int Index; }
    pub Id Make(int origin, int index) { return Id(origin, index); }";

pub(super) fn equality() -> Case {
    let case = Case::new(include_str!("equality.lite"));
    case.write("ids.lite", IDS);
    case
}

#[test]
fn a04_structural_equality_and_key_capability_are_distinct() {
    let case = equality();
    case.check();
    let api = case.report(&["api", "main.lite", "--no-gc"], 0);
    let record = named(&api["types"], "Record");
    assert_eq!(record["equatable_if"], json!(["T"]));
    assert_eq!(record["key"], false);
    assert_eq!(named(&api["types"], "Box")["key"], true);
    assert_eq!(named(&api["enums"], "Label")["key"], true);
    let ids = case.report(&["api", "ids.lite", "--no-gc"], 0);
    let id = named(&ids["types"], "Id");
    assert_eq!(id["fields"], json!([]));
    assert_eq!(id["equatable"], true);
    assert_eq!(id["key"], true);
    let src = "type Id { int Index; }
        int Main() { let a = Id(1); if (a == Id(1)) { return 42; } return 0; }";
    Case::new(src).check();
    reject(
        &src.replace("a == Id(1)", "Set { a }.Contains(a)"),
        &["E1501"],
        "Set { a }",
    );
    for expr in [
        "SymbolId(3) == NameId(3)",
        "'A' == 65",
        "[1] == [1]",
        "Set { 1 } == Set { 1 }",
    ] {
        let src = format!(
            "key type SymbolId {{ int N; }} key type NameId {{ int N; }}
            int Main() {{ let same = {expr}; return 0; }}"
        );
        reject(&src, &["E1501", "E0104"], expr);
    }
}

#[test]
fn a04_private_fields_and_defining_modules_participate() {
    let comparison = "left.Make(1, 2) == right.Make(1, 2)";
    let case = Case::new(&format!(
        "import left; import right;
        int Main() {{ let answer = {comparison}; return 0; }}"
    ));
    case.write("left.lite", IDS);
    case.write("right.lite", IDS);
    case.error(&["E1501", "E0104"], comparison);

    let case = Case::new(
        "import ids;
        int Main() { let a = ids.Make(); let same = a == a; return 0; }",
    );
    case.write(
        "ids.lite",
        "type Hidden { List<int> Data; }
        pub type Id { Hidden Secret; }
        pub Id Make() { return Id(Hidden([1])); }",
    );
    case.error(&["E1501", "E0104"], "a == a");
}

#[test]
fn a04_invalid_keys_and_comparisons_fail_before_instantiation() {
    for (decl, site) in [
        ("type Fake : Key { int Value; }", "Key"),
        ("type Fake : Equatable { int Value; }", "Equatable"),
        ("key type Box<T> { T Value; }", "T Value"),
        (
            "key enum Bad { Ok, Broken(List<int>) }",
            "Broken(List<int>)",
        ),
        (
            "type Id { int N; } key type Outer { Id Hidden; }",
            "Id Hidden",
        ),
        ("bool Same<T>(T a, T b) { return a == b; }", "a == b"),
        (
            "V? Lookup<K, V>(Dictionary<K, V> table, K key) where K : Equatable {
            return table.TryGet(key); }",
            "Dictionary<K, V>",
        ),
    ] {
        reject(
            &format!("{decl} int Main() {{ return 0; }}"),
            &["E1501", "E1502", "E1001"],
            site,
        );
    }
}

#[test]
fn a05_multiple_constraints_and_shared_contracts() {
    Case::new(CONSTRAINTS).check();
    let no_impl = CONSTRAINTS.replace(" : Named, Ranked, Alias", "");
    reject(
        &no_impl.replace("if (Total(item, item) != 42) { return 1; }", ""),
        &["E1502", "E1002"],
        "Total(item, item)",
    );
    let unused = "interface Named { int Number(); }
        int Bad<T>(T item) where T : Named { return item.Rank(); }
        int Main() { return 0; }";
    reject(unused, &["E1502", "E0108", "E1001"], "item.Rank()");
    let conflict = CONSTRAINTS.replace(
        "interface Alias { int Number(); }",
        "interface Alias { bool Number(); }",
    );
    let d = reject(&conflict, &["E1502"], "Ranked, Alias");
    related(&d, &conflict, "interface Named { int Number(); }");
    related(&d, &conflict, "interface Alias { bool Number(); }");
}

#[test]
fn a05_cross_module_implementation_and_inaccessible_constraint() {
    let src = "import model;
        type Local : model.Named {
            int Value;
            pub int Number() { return this.Value; }
        }
        int Main() { return model.Read(Local(42)); }";
    let case = Case::new(src);
    case.write(
        "model.lite",
        "pub interface Named { int Number(); }
        interface Internal { int Number(); }
        pub int Read<T>(T item) where T : Named { return item.Number(); }",
    );
    case.check();
    case.write("main.lite", &src.replace("model.Named", "model.Internal"));
    case.error(&["E0604"], "model.Internal");
}

#[test]
fn a05_unused_implementation_must_match_every_permission_and_error() {
    let contract = "mut int? Read(mut int pos) throws Fault;";
    for method in [
        "pub int? Read(mut int index) throws Fault { return None; }",
        "pub mut int? Read(int index) throws Fault { return None; }",
        "pub mut int Read(mut int index) throws Fault { return 0; }",
        "pub mut int? Read(mut int index) throws Other { return None; }",
        "pub mut int? Read(mut int index) { return None; }",
        "mut int? Read(mut int index) throws Fault { return None; }",
    ] {
        let src = format!(
            "enum Fault {{ Bad }} enum Other {{ Bad }}
            interface Reader {{ {contract} }}
            mutable type Device : Reader {{ mut int N; {method} }}
            int Main() {{ return 0; }}"
        );
        let d = reject(&src, &["E1502", "E0604"], method);
        related(&d, &src, contract);
    }
}

#[test]
fn a05_constraint_visibility_and_growing_specializations() {
    let src = "interface Hidden { int Value(); }
        pub int Read<T>(T x) where T : Hidden { return x.Value(); }
        int Main() { return 0; }";
    reject(src, &["E0604", "E1502"], "where T : Hidden");

    let src = "interface Named { int Number(); }
        type Box<T> : Named { T Item; pub int Number() { return 1; } }
        int Grow<T>(T x) where T : Named { return Grow(Box<T>(x)); }
        int Main() { return Grow(Box<int>(1)); }";
    reject(src, &["E1003"], "Grow(Box<T>(x))");
}

#[test]
fn a06_two_sinks_reborrow_views_and_return_write_access_on_error() {
    let case = Case::new(REPORT);
    case.check();
    let api = case.report(&["api", "main.lite", "--no-gc"], 0);
    let report = named(&api["functions"], "ReportAll");
    assert_eq!(report["params"][0]["mode"], "mut");
    assert_eq!(report["params"][1]["mode"], "read");
    assert_eq!(
        report["type_parameters"],
        json!([{"name":"S","constraint":"borrow"}])
    );
    assert_eq!(
        report["constraints"],
        json!([{"parameter":"S","bounds":["DiagnosticSink"]}])
    );
    let sink = named(&api["interfaces"], "DiagnosticSink");
    assert_eq!(named(&sink["methods"], "Report")["receiver"], "mut");
    for name in ["Builder", "Counter"] {
        let ty = named(&api["types"], name);
        assert_eq!(named(&ty["methods"], "Report")["receiver"], "mut");
        assert_eq!(ty["implements"], json!(["DiagnosticSink"]));
    }
}

#[test]
fn a06_borrow_cannot_be_saved_moved_or_returned_even_for_int() {
    for stmt in [
        "let saved = item;",
        "let saved = move item;",
        "let saved = Some(item);",
        "let saved = List<T>();",
        "let saved = Box<T>(item);",
    ] {
        let src = format!(
            "type Box<T> {{ T Value; }}
            void Bad<borrow T>(T item) {{ {stmt} }}
            int Main() {{ Bad(42); return 0; }}"
        );
        reject(&src, &["E1503", "E0203", "E1001"], stmt);
    }
    for (decl, site) in [
        ("T Bad<borrow T>(T item) { return item; }", "T Bad"),
        ("void Bad<borrow T>(move T item) {}", "move T item"),
    ] {
        reject(
            &format!("{decl} int Main() {{ return 0; }}"),
            &["E1503", "E1001", "E0203"],
            site,
        );
    }
    reject(
        "type Bad<borrow T> { T Field; } int Main() { return 0; }",
        &["E1503", "E1001", "E0005"],
        "borrow T",
    );
}

#[test]
fn a06_generic_reborrows_respect_permissions_and_paths() {
    let readonly = "interface Sink { mut void Report(int value); }
        void Bad<borrow T>(T sink) where T : Sink { sink.Report(1); }
        int Main() { return 0; }";
    let d = reject(readonly, &["E1503", "E0202", "E1502"], "sink.Report(1)");
    related(&d, readonly, "mut void Report(int value);");

    let overlap = "void Both<borrow S>(mut S a, mut S b) {}
        void Relay<borrow S>(mut S x) { Both(mut x, mut x); }
        int Main() { var n = 1; Relay(mut n); return 0; }";
    let d = reject(overlap, &["E0204"], "mut x");
    related(&d, overlap, "Both(mut x,");

    let view = "void Write<borrow T>(mut T item) {}
        int Main() { let xs = [1]; let v = xs[..]; Write(mut v); return 0; }";
    reject(view, &["E1503", "E0202", "E0206", "E0901"], "mut v");
}
