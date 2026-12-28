use super::*;

// Include resolution of nested type references, without requiring an
// executable plan for a deliberately ill-typed call.
fn analyze_source(source: &str) -> (Facts, Vec<Diagnostic>) {
    struct NoFiles;
    impl crate::project::Provider for NoFiles {
        fn sibling(&self, _: &str) -> std::io::Result<Vec<u8>> {
            Err(std::io::ErrorKind::NotFound.into())
        }
    }
    let (files, program) =
        crate::project::load_sources("main.lite", source.as_bytes(), &NoFiles, false).unwrap();
    let (facts, errors) = super::super::analyze(&program);
    let mut all = files.diagnostics;
    all.extend(errors);
    (facts, all)
}

fn valid(src: &str) -> Facts {
    let (facts, diagnostics) = analyze_source(src);
    assert!(diagnostics.is_empty(), "{src}\n{diagnostics:?}");
    facts
}

fn rejected(src: &str, code: &str) -> Diagnostic {
    let (_, errors) = analyze_source(src);
    errors
        .iter()
        .find(|d| d.code == code)
        .unwrap_or_else(|| panic!("{src}\nexpected {code}, got {errors:?}"))
        .clone()
}

fn site(src: &str, text: &str) -> Span {
    let start = src.find(text).unwrap();
    Span::new(start, start + text.len())
}

#[test]
fn method_substitutions_are_simultaneous_and_scoped() {
    let src = "type Pair<A,B> { A Left; B Right; }
        type Box<T> {
            T Value;
            Pair<T,U> Attach<U>(T first, U second) { return Pair<T,U>(first,second); }
        }
        Pair<U,int> Relay<U>(Box<U> b, U first) { return b.Attach(first,42); }
        int Main() {
            let box = Box<int>(1);
            let p = box.Attach(b'A',42);
            let q = box.Attach<int>(1,b'B');
            return p.Right + q.Left;
        }";
    let facts = valid(src);
    let call = site(src, "b.Attach(first,42)");
    assert_eq!(facts.type_args[&call], [Ty::Param("U".into()), Ty::Int]);
    assert_eq!(facts.types[&call].to_string(), "Pair<U, int>");
    for text in ["box.Attach(b'A',42)", "box.Attach<int>(1,b'B')"] {
        let call = site(src, text);
        assert_eq!(facts.owner_arity[&call], 1);
        assert_eq!(facts.type_args[&call], [Ty::Int, Ty::Int]);
        assert_eq!(facts.receiver_modes[&call], Mode::Read);
        assert_eq!(facts.types[&call].to_string(), "Pair<int, int>");
    }
    rejected(&src.replace("Attach<int>", "Attach<int,int>"), "E1001");
    rejected(&src.replace("Attach<U>", "Attach<T>"), "E1001");
}

#[test]
fn shared_contracts_are_compared_after_substitution_and_keep_both_origins() {
    let src = "enum Fault<T> { Failed(T) }
        interface A<T> { T? Get(T x) throws Fault<T>; }
        interface B { int? Get(int y) throws Fault<int>; }
        type Device : A<int>, B {
            pub int? Get(int n) throws Fault<int> { return Some(n); }
        }
        int? Read<T>(T reader) throws Fault<int> where T : A<int>, B {
            return reader.Get(b'*')?;
        }
        int Main() { return 0; }";
    for order in ["A<int>, B", "B, A<int>"] {
        let source = src.replace("A<int>, B", order);
        let facts = valid(&source);
        let call = site(&source, "reader.Get(b'*')");
        let member = Span::new(call.start + 7, call.start + 10);
        let origins = source
            .match_indices("Get(")
            .take(2)
            .map(|(i, _)| Span::new(i, i + 3))
            .collect::<Vec<_>>();
        assert_eq!(facts.contracts[&member], origins);
        assert!(!facts.resolved.contains_key(&member));
        assert_eq!(facts.dispatch[&call].interface, "A");
        assert_eq!(facts.types[&call], Ty::Option(Box::new(Ty::Int)));
        assert_eq!(facts.throws[&call].to_string(), "Fault<int>");
        assert!(!facts.calls.contains_key("Read"));
    }
    for change in [
        "mut int? Get(int y) throws Fault<int>",
        "int? Get(mut int y) throws Fault<int>",
        "int? Get(int y) throws Fault<byte>",
        "int Get(int y) throws Fault<int>",
    ] {
        let bad = src.replace("int? Get(int y) throws Fault<int>", change);
        let (facts, errors) = analyze_source(&bad);
        assert!(errors.iter().any(|e| {
            e.code == "E1502"
                && e.related
                    .iter()
                    .any(|(_, role)| role == "previous_contract")
        }));
        let call = site(&bad, "reader.Get(b'*')");
        assert!(facts.invalid_calls.contains(&call));
        assert!(!facts.dispatch.contains_key(&call));
    }
}

#[test]
fn forwarded_bounds_substitute_the_callee_and_the_implementation() {
    let src = "interface Sink<T> { void Put(T item); }
        type Writer<X> : Sink<List<X>> { pub void Put(List<X> items) {} }
        void Send<T,borrow S>(T item, S dst) where S : Sink<T> { dst.Put(item); }
        void Forward<P,borrow R>(List<P> xs, R out) where R : Sink<List<P>> { Send(xs,out); }
        int Main() { Forward([42], Writer<int>()); return 0; }";
    valid(src);
    for bad in [
        src.replace(" : Sink<List<X>>", ""),
        src.replace(" where R : Sink<List<P>>", ""),
        src.replace(" : Sink<List<X>>", " : Sink<List<X>>, Sink<int>"),
        src.replace("pub void Put", "void Put"),
        src.replace("pub void Put", "pub void Put<U>"),
        src.replace("items) {}", "items) where X : Key {}"),
    ] {
        rejected(&bad, "E1502");
    }
    let bad = src.replace("Writer<int>()", "Writer<byte>()");
    let d = rejected(&bad, "E1502");
    assert_eq!(d.primary, site(&bad, "Writer<byte>()"));
    assert_eq!(d.expected_type.as_deref(), Some("Sink<List<int>>"));
    assert_eq!(d.actual_type.as_deref(), Some("Sink<List<byte>>"));
    assert!(
        d.related
            .iter()
            .any(|(at, role)| *at == site(&bad, "Sink<List<X>>") && role == "available_bound")
    );
}

#[test]
fn interface_constraints_and_visibility_are_checked_even_without_calls() {
    let src = "pub interface Lookup<K,V> where K : Key { V? Find(K id); }
        pub type Store<K,V> : Lookup<K,V> where K : Key {
            pub V? Find(K id) { return None; }
        }
        pub void Use<K,S>(K k, S s) where K : Key where S : Lookup<K,int> {
            let x = s.Find(k);
        }
        int Main() { return 0; }";
    valid(src);
    rejected(
        &src.replace("where K : Key where S", "where K : Equatable where S"),
        "E1501",
    );
    rejected(&src.replace("where K : Key {\n", "{\n"), "E1501");
    rejected(&src.replace("pub interface", "interface"), "E0604");
    rejected(&src.replace("Lookup<K,int>", "Lookup<K>"), "E1001");
    rejected(&src.replace("where K : Key", "where K : Key<int>"), "E1001");
    rejected(
        &src.replace("Lookup<K,int>", "Lookup<K,Hidden>")
            .replace("int Main()", "type Hidden {} int Main()"),
        "E0604",
    );
}

#[test]
fn neither_bounds_nor_return_types_choose_generic_arguments() {
    let src = "interface Reader<A> { A Read(); }
        type Value : Reader<int> { pub int Read() { return 42; } }
        T Head<borrow R,T>(R reader) where R : Reader<T> { return reader.Read(); }
        int Main() { return Head<Value,int>(Value()); }";
    valid(src);
    rejected(&src.replace("Head<Value,int>", "Head"), "E1002");
    let via_callback = "int Next(byte n) { return n.ToInt(); }
        U Apply<T,U>(T x, borrow fn(T) -> U f) { return f(x); }
        int Main() { return Apply(b'*',Next); }";
    let facts = valid(via_callback);
    assert_eq!(
        facts.type_args[&site(via_callback, "Apply(b'*',Next)")],
        [Ty::Byte, Ty::Int]
    );
    rejected(&via_callback.replace(",Next", ",x => x.ToInt()"), "E1002");
    rejected(&via_callback.replace("Apply(b'*'", "Apply(42"), "E1002");
}

#[test]
fn signature_and_storage_restrictions_apply_inside_callbacks() {
    for (declaration, code) in [
        ("type Holder { fn(int) -> int Fn; }", "E1701"),
        ("enum Bad { Saved(borrow fn() -> void) }", "E1703"),
        ("void Use(List<fn() -> int> callbacks) {}", "E1701"),
        ("void Use(fn(move int) -> void f) {}", "E0203"),
        ("void Use(fn(int) -> StringView f) {}", "E0902"),
        ("void Use(fn() -> borrow fn() -> void f) {}", "E1703"),
        ("void Use(fn() -> int throws int f) {}", "E0802"),
        ("void Use<borrow T>(fn() -> T f) {}", "E1503"),
        ("void Use(fn(Missing) -> void f) {}", "E0103"),
    ] {
        rejected(&format!("{declaration} int Main() {{ return 0; }}"), code);
    }
}

#[test]
fn failed_calls_keep_candidates_and_substitutions_without_edges() {
    let src = include_str!("../../../tests/checker/hand/batch_payload/main.lite");
    let (facts, errors) = analyze_source(src);
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert_eq!(errors[0].code, "E1502");
    assert_eq!(errors[0].primary, Span::new(618, 623));
    let at = Span::new(599, 651);
    assert!(facts.invalid_calls.contains(&at));
    assert_eq!(facts.types[&at], Ty::Void);
    assert_eq!(facts.type_args[&at], [Ty::Int, Ty::Named("Total".into())]);
    assert_eq!(facts.owner_arity[&at], 1);
    assert_eq!(facts.receiver_modes[&at], Mode::Read);
    assert!(!facts.calls.contains_key("Main"));
    let (facts, errors) = analyze_source(include_str!(
        "../../../tests/checker/hand/box_args/main.lite"
    ));
    assert_eq!(errors.len(), 1, "{errors:?}");
    let at = Span::new(148, 158);
    assert!(facts.invalid_calls.contains(&at));
    assert_eq!(facts.types[&at], Ty::Byte);
    assert!(!facts.calls.contains_key("Main"));
}

#[test]
fn method_shadow_and_missing_forwarded_bounds_have_one_root_each() {
    let src = include_str!("../../../tests/checker/hand/method_shadow/main.lite");
    let (_, errors) = analyze_source(src);
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert_eq!(errors[0].code, "E1001");
    assert_eq!(errors[0].primary, Span::new(30, 31));
    assert_eq!(errors[0].related[0].0, Span::new(9, 10));

    let src = include_str!("../../../tests/checker/hand/bound_forward/main.lite");
    let (facts, errors) = analyze_source(src);
    let call = site(src, "Read(item)");
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert_eq!(errors[0].code, "E1502");
    assert_eq!(errors[0].primary, call);
    assert!(
        errors[0]
            .related
            .iter()
            .any(|(s, _)| *s == Span::new(130, 134))
    );
    assert!(
        errors[0]
            .related
            .iter()
            .any(|(s, _)| *s == Span::new(63, 69))
    );
    assert!(facts.invalid_calls.contains(&call));
    assert!(!facts.calls.contains_key("Unused"));
}

#[test]
fn broken_implementation_is_not_proof_for_a_call() {
    let src = "interface Source<T> { T Read(); }
        type Broken : Source<byte> { pub int Read() { return 0; } }
        byte Invoke<S>(S x) where S : Source<byte> { return x.Read(); }
        int Main() { return Invoke(Broken()); }";
    let (facts, errors) = analyze_source(src);
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert_eq!(errors[0].code, "E1502");
    assert_eq!(errors[0].expected_type.as_deref(), Some("fn() -> byte"));
    assert_eq!(errors[0].actual_type.as_deref(), Some("fn() -> int"));
    let call = site(src, "Invoke(Broken())");
    assert!(facts.invalid_calls.contains(&call));
    assert_eq!(facts.types[&call], Ty::Byte);
    assert!(!facts.calls.contains_key("Main"));
}

#[test]
fn callback_arguments_check_error_and_mode_before_invoking() {
    let src = "enum Fault { Bad }
        int Run(fn(int) -> int f) { return f(42); }
        int Next(int value) { return value; }
        int Main() { return Run(Next); }";
    valid(src);
    for bad in [
        src.replace("Next(int value)", "Next(mut int value)"),
        src.replace("Next(int value)", "Next(int value) throws Fault"),
    ] {
        let d = rejected(&bad, "E1701");
        assert_eq!(d.primary.start, bad.rfind("Next").unwrap());
        assert_eq!(d.expected_type.as_deref(), Some("fn(int) -> int"));
    }
    let bad = src
        .replace(
            "int Next(int value) { return value; }",
            "int Relay(borrow fn(int) -> int next) { return Run(next); }",
        )
        .replace("Run(Next)", "0");
    let d = rejected(&bad, "E1703");
    assert_eq!(d.primary.start, bad.rfind("next").unwrap());
    assert!(
        d.related
            .iter()
            .any(|(_, reason)| reason == "borrow_parameter")
    );
}
