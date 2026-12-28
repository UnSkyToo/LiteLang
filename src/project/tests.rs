use super::*;
use std::cell::RefCell;

#[derive(Default)]
struct Memory<'a> {
    files: BTreeMap<&'a str, &'a str>,
    reads: RefCell<Vec<String>>,
}

impl Provider for Memory<'_> {
    fn sibling(&self, name: &str) -> io::Result<Vec<u8>> {
        self.reads.borrow_mut().push(name.into());
        self.files
            .get(name)
            .map(|text| text.as_bytes().to_vec())
            .ok_or_else(|| io::ErrorKind::NotFound.into())
    }
}

fn files<'a>(pairs: &[(&'a str, &'a str)]) -> Memory<'a> {
    Memory {
        files: pairs.iter().copied().collect(),
        ..Memory::default()
    }
}

fn load_error(entry: &str, dir: &Memory<'_>) -> (Sources, Diagnostic) {
    let (mut sources, _) = load_sources("root.lite", entry.as_bytes(), dir, false).unwrap();
    let first = sources.diagnostics.remove(0);
    (sources, first)
}

#[test]
fn diamond_imports_load_once_and_resolve_to_distinct_symbols() {
    let dir = files(&[
        (
            "a",
            "import sharedlib; int Local(){return 1;} pub int Read(){return Local()+sharedlib.Get();}",
        ),
        (
            "b",
            "import sharedlib; int Local(){return 2;} pub int Read(){return Local()+sharedlib.Get();}",
        ),
        ("sharedlib", "pub int Get(){return 4;}"),
    ]);
    let (sources, program) = load_sources(
        "root.lite",
        b"import a; import b; int Main(){return a.Read()+b.Read();}",
        &dir,
        false,
    )
    .unwrap();
    assert_eq!(&*dir.reads.borrow(), &["a", "sharedlib", "b"]);
    assert_eq!(sources.files.len(), 4);
    let a = program
        .functions
        .iter()
        .find(|f| f.name.text == "a$Local")
        .unwrap();
    let b = program
        .functions
        .iter()
        .find(|f| f.name.text == "b$Local")
        .unwrap();
    assert_eq!(a.span.start, b.span.start);
    assert_ne!(a.span, b.span);
    assert_eq!(sources.files[b.span.file].path, "b.lite");
}

#[test]
fn cycles_report_edges_in_different_files() {
    let dir = files(&[("a", "import b;"), ("b", "import c;"), ("c", "import a;")]);
    let (sources, d) = load_error("import a; int Main(){return 0;}", &dir);
    assert_eq!(d.code, "E0603");
    assert!(d.message.contains("a → b → c → a"));
    assert_eq!(sources.files[d.primary.file].path, "c.lite");
    assert_eq!(
        d.related.iter().map(|(s, _)| s.file).collect::<Vec<_>>(),
        [1, 2]
    );
}

#[test]
fn privileged_names_cannot_be_supplied_by_user_files() {
    let dir = files(&[("io", "pub string ReadStdinUtf8(){return \"x\";}")]);
    let (_, program) = load_sources(
        "root.lite",
        b"import std.io; int Main(){return 0;}",
        &dir,
        false,
    )
    .unwrap();
    assert!(dir.reads.borrow().is_empty());
    assert_eq!(program.functions.iter().filter(|f| f.external).count(), 4);
    for root in [
        "string RawRead() throws InputError;",
        "import std.io; int Main(){io.RawFlush();return 0;}",
        "import std.io; import io; int Main(){return 0;}",
        "import std.io; int Main(){let io=2;return io;}",
    ] {
        let (_, d) = load_error(root, &dir);
        assert!(matches!(d.code, "E0604" | "E0602"), "{d:?}");
    }
}

#[test]
fn failure_signature_uses_the_resolved_callee_across_files() {
    let dir = files(&[(
        "reader",
        "pub type Fault {} pub int Read(string s) throws Fault {throw Fault();}",
    )]);
    let result = crate::check_sources(
        "main.lite",
        b"import reader; int Main(){return reader.Read(\"x\");}",
        &dir,
        false,
        true,
    );
    let Err(ProjectError::Source(sources, mut errors)) = result else {
        panic!("missing unhandled error")
    };
    let signature = "int reader.Read(string s) throws reader.Fault";
    let json = crate::report::project_errors(&sources, &mut errors);
    assert_eq!(json["diagnostics"][0]["callee_signature"], signature);
    assert!(crate::report::project_text(&sources, &mut errors).contains(signature));
}

#[test]
fn library_visibility_is_checked_transitively() {
    for signature in [
        "pub type Outer { pub Hidden X; }",
        "pub enum Failure { Bad(Hidden) }",
        "pub void F() throws Hidden {}",
        "pub type Outer { pub Hidden F(){return Hidden();} }",
        "pub type Outer { pub List<Hidden?> Values; }",
        "pub enum Failure<T> { Bad(Wrapper<T, Hidden>) }",
    ] {
        let (_, d) = load_error(&format!("type Hidden {{}} {signature}"), &Memory::default());
        assert_eq!(d.code, "E0604");
        assert_eq!(d.related[0].1, "private_declaration");
    }
}

#[test]
fn private_fields_and_methods_are_not_part_of_public_signatures() {
    let (sources, _) = load_sources(
        "root.lite",
        b"type Hidden {} pub type Outer { Hidden X; Hidden F(){return Hidden();} }",
        &Memory::default(),
        true,
    )
    .unwrap();
    assert!(sources.diagnostics.is_empty(), "{:?}", sources.diagnostics);
}

#[test]
fn api_keeps_ordered_constraints_and_qualified_nested_arguments() {
    let dir = files(&[("dep", "pub type Box<X> { pub X Value; pub constructor; }")]);
    let checked = crate::check_sources(
        "model.lite",
        b"import dep;
          pub enum Either<T,U> { First(T), Second(List<dep.Box<U?>>) }
          pub Either<T,U> Left<T,U>(T x) { return Either<T,U>.First(x); }",
        &dir,
        true,
        true,
    )
    .unwrap();
    let api = crate::report::project_api(&checked);
    let params = serde_json::json!([
        {"name":"T","constraint":"value"}, {"name":"U","constraint":"value"}
    ]);
    let enumeration = &api["enums"][0];
    assert_eq!(enumeration["type_parameters"], params);
    assert_eq!(
        enumeration["variants"][1]["payload"],
        "List<dep.Box<Option<U>>>"
    );
    let function = &api["functions"][0];
    assert_eq!(function["type_parameters"], params);
    assert_eq!(function["return_type"], "Either<T, U>");
    assert!(!api.to_string().contains('$'));
}

#[test]
fn generic_owners_and_arguments_resolve_in_their_declaring_file() {
    let dir = files(&[(
        "model",
        "
        pub type Item {}
        pub type Box<T> {
            pub T Value;
            pub constructor;
            pub List<T?> Values() { return [Some(this.Value)]; }
        }
        pub enum Tag<T> { Item(T) }
        pub Box<T> Make<T>(T x) { return Box<T>(x); }
    ",
    )]);
    let (sources, program) = load_sources(
        "root.lite",
        b"import model;
          model.Box<model.Item> Wrap(model.Item i) { return model.Make<model.Item>(i); }
          int Get(model.Tag<int> t) { return match(t) { model.Tag<int>.Item(n) => n }; }",
        &dir,
        true,
    )
    .unwrap();
    assert!(sources.diagnostics.is_empty(), "{:?}", sources.diagnostics);
    let owner = &program.types[1];
    assert_eq!(owner.name.text, "model$Box");
    let t = Ty::Param("T".into());
    assert_eq!(owner.fields[0].ty.ty, t);
    assert_eq!(
        owner.methods[0].ret.ty,
        Ty::List(Box::new(Ty::Option(Box::new(t.clone()))))
    );
    let make = &program.functions[2];
    assert_eq!(make.ret.ty, Ty::Generic("model$Box".into(), vec![t]));
    let wrap = &program.functions[0];
    let item = Ty::Named("model$Item".into());
    assert_eq!(
        wrap.ret.ty,
        Ty::Generic("model$Box".into(), vec![item.clone()])
    );
    let StmtKind::Return(Some(expr)) = &wrap.body[0].kind else {
        panic!()
    };
    let ExprKind::Call(callee, _) = &expr.kind else {
        panic!()
    };
    let ExprKind::Generic(base, args) = &callee.kind else {
        panic!()
    };
    assert!(matches!(&base.kind, ExprKind::Name(n) if n.text == "model$Make"));
    assert_eq!(args[0].ty, item);
    let StmtKind::Return(Some(expr)) = &program.functions[1].body[0].kind else {
        panic!()
    };
    let ExprKind::Match(_, arms) = &expr.kind else {
        panic!()
    };
    assert_eq!(arms[0].pattern.text, "model$Tag.Item");
    assert_eq!(arms[0].type_args[0].ty, Ty::Int);
}

#[test]
fn a_broken_body_preserves_its_imports_and_independent_failures() {
    let dir = files(&[
        ("a", "pub int A(){return 1 + ;}"),
        ("b", "int B(){return 1;}"),
    ]);
    let (sources, program) = load_sources(
        "root.lite",
        b"import b; import a; int Main(){let x = ; return a.A()+b.B();}",
        &dir,
        false,
    )
    .unwrap();
    assert_eq!(sources.files.len(), 3);
    assert_eq!(program.functions.len(), 3);
    let ordered: Vec<_> = sources
        .diagnostics
        .iter()
        .map(|d| (d.primary.file, d.code))
        .collect();
    assert_eq!(ordered, [(2, "E0005"), (0, "E0005"), (0, "E0604")]);
    assert_eq!(sources.diagnostics[2].related[0].0.file, 1);
}

#[test]
fn invalid_bytes_end_the_file_without_completing_a_path_or_a_body() {
    for tail in ["import partial", "int Bad(){ return "] {
        let dir = files(&[("good", "pub int F(){return 1;}")]);
        let mut bytes = format!("import good; {tail}").into_bytes();
        let offset = bytes.len();
        bytes.extend_from_slice(b"\xff; }");
        let (sources, program) = load_sources("m.lite", &bytes, &dir, false).unwrap();
        assert_eq!(&*dir.reads.borrow(), &["good"]);
        assert_eq!(program.functions.len(), 1);
        assert_eq!(program.functions[0].name.text, "good$F");
        assert_eq!(sources.diagnostics.len(), 1, "{:?}", sources.diagnostics);
        let d = &sources.diagnostics[0];
        assert_eq!(d.code, "E0000");
        assert_eq!(d.primary, Span::new(offset, offset + 1));
        assert_eq!(d.recovery, Some("stop"));
    }
}

#[test]
fn invalid_type_parameters_and_constructors_point_to_the_declaration() {
    let dir = files(&[("model", "pub type Value {}")]);
    for (source, site, code) in [
        ("import model; type Box<model> {}", "model", "E1001"),
        ("type Box<T,T> {}", "T", "E1001"),
        ("type Box<List> {}", "List", "E1001"),
        (
            "pub type Box { int X; pub constructor; }",
            "pub constructor;",
            "E0604",
        ),
        ("type Box { pub constructor; }", "pub constructor;", "E0604"),
        ("pub enum Option<T> { Some(T), None }", "Option", "E0101"),
    ] {
        let (_, error) = load_error(source, &dir);
        let start = source.rfind(site).unwrap();
        assert_eq!(error.code, code, "{source}");
        assert_eq!(error.primary, Span::new(start, start + site.len()));
    }
}

#[test]
fn library_roots_exclude_private_methods_but_follow_their_calls() {
    let dir = files(&[("dep", "pub void Imported() { print(\"ok\"); }")]);
    let checked = crate::check_sources(
        "root.lite",
        b"import dep;
          mutable type Node { int N; }
          pub type Worker<T> {
              void Trace() { dep.Imported(); }
              pub void Start() { this.Trace(); }
              void Dead() { let n = shared Node(0); }
          }
          type Other { pub void Hidden() {} }
          pub void F() {}",
        &dir,
        true,
        true,
    )
    .unwrap();
    assert_eq!(checked.roots, ["Worker.Start", "F"]);
    assert!(checked.deps.reachable.contains("Worker.Trace"));
    assert!(checked.deps.requires_gc("Worker.Dead"));
    assert!(!checked.deps.reachable.contains("Worker.Dead"));
    let summary = crate::report::project_api(&checked);
    assert_eq!(
        summary,
        crate::report::api("root.lite", &checked.program, &checked.deps)
    );
    assert_eq!(summary["io"], serde_json::json!(["stdout"]));
    assert_eq!(summary["requires_gc"], false);
    let worker = &summary["types"][0];
    assert_eq!(
        worker["type_parameters"],
        serde_json::json!([{"name":"T","constraint":"value"}])
    );
    assert_eq!(worker["methods"].as_array().unwrap().len(), 1);
    assert_eq!(worker["methods"][0]["io"], summary["io"]);
}
