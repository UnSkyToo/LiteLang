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
    for tail in [
        "import partial",
        "import partial as p",
        "int Bad(){ return ",
        "interface Bad { int Read();",
    ] {
        let dir = files(&[("good", "pub int F(){return 1;}")]);
        let mut bytes = format!("import good; {tail}").into_bytes();
        let offset = bytes.len();
        bytes.extend_from_slice(b"\xff; }");
        let (sources, program) = load_sources("m.lite", &bytes, &dir, false).unwrap();
        assert_eq!(&*dir.reads.borrow(), &["good"]);
        assert_eq!(program.functions.len(), 1);
        assert_eq!(program.functions[0].name.text, "good$F");
        assert!(program.aliases.is_empty() && program.interfaces.is_empty());
        assert_eq!(sources.diagnostics.len(), 1, "{:?}", sources.diagnostics);
        let d = &sources.diagnostics[0];
        assert_eq!(d.code, "E0000");
        assert_eq!(d.primary, Span::new(offset, offset + 1));
        assert_eq!(d.recovery, Some("stop"));
    }
}

#[test]
fn aliases_rewrite_interfaces_constraints_and_collection_items_in_file_mode() {
    let dir = files(&[
        (
            "reader",
            "import model as m;
            pub interface Reader { m.Token Read(m.Token x) throws m.Fault; }
            pub key type Box<T> : Reader where T : Key {
                pub T Value;
                pub m.Token Read(m.Token x) throws m.Fault {return x;}
            }
            pub enum Choice<T> where T : Reader { Ok(T) }
            pub void Walk<borrow S>(S src) where S : Reader {
                let data = Dictionary<m.Token, int> { m.Make(): m.Value(), ..m.Rest() };
                let items = [..m.Many()];
            }",
        ),
        (
            "model",
            "pub key type Token { int Code; } pub type Fault {}
            pub Token Make() {return Token(1);} pub int Value() {return 42;}
            pub Dictionary<Token, int> Rest() {return Dictionary<Token, int>();}
            pub List<Token> Many() {return [Make()];}",
        ),
    ]);
    let (sources, p) = load_sources(
        "main.lite",
        b"import reader as r; void Run<borrow T>(T item) where T : r.Reader { r.Walk(item); }",
        &dir,
        true,
    )
    .unwrap();
    assert!(sources.diagnostics.is_empty(), "{:?}", sources.diagnostics);
    assert_eq!(p.aliases.len(), 2);
    assert_eq!(p.interfaces[0].name.text, "reader$Reader");
    let method = &p.interfaces[0].methods[0];
    assert_eq!(method.ret.ty, Ty::Named("model$Token".into()));
    assert_eq!(method.params[0].ty.ty, method.ret.ty);
    assert_eq!(
        method.throws.as_ref().unwrap().ty,
        Ty::Named("model$Fault".into())
    );
    assert!(p.types[0].key);
    assert_eq!(p.types[0].constraints[0].bounds[0].text, "Key");
    assert_eq!(p.types[0].implements[0].text, "reader$Reader");
    assert_eq!(p.enums[0].constraints[0].bounds[0].text, "reader$Reader");
    for f in &p.functions[..2] {
        assert_eq!(f.borrowed[0].text, f.type_params[0].text);
        assert_eq!(f.params[0].ty.ty, Ty::Param(f.borrowed[0].text.clone()));
        assert_eq!(f.constraints[0].bounds[0].text, "reader$Reader");
    }
    let walk = &p.functions[1];
    let StmtKind::Bind { init, .. } = &walk.body[0].kind else {
        panic!()
    };
    let ExprKind::Collection(_, refs, items) = &init.kind else {
        panic!()
    };
    assert_eq!(refs[0].ty, method.ret.ty);
    let ExprKind::Pair(k, v) = &items[0].kind else {
        panic!()
    };
    let ExprKind::Spread(rest) = &items[1].kind else {
        panic!()
    };
    let StmtKind::Bind { init, .. } = &walk.body[1].kind else {
        panic!()
    };
    let ExprKind::List(items) = &init.kind else {
        panic!()
    };
    let ExprKind::Spread(many) = &items[0].kind else {
        panic!()
    };
    for (expr, key) in [
        (k, "model$Make"),
        (v, "model$Value"),
        (rest, "model$Rest"),
        (many, "model$Many"),
    ] {
        let ExprKind::Call(callee, _) = &expr.kind else {
            panic!()
        };
        assert!(matches!(&callee.kind, ExprKind::Name(n) if n.text == key));
    }
}

#[test]
fn private_names_in_nested_types_and_bounds_point_to_the_exact_token() {
    let dir = files(&[("dep", "type Hidden {} interface Private { int Read(); }")]);
    let text = "import dep as d; pub interface Uses {
        Dictionary<int, List<d. // Hidden is not the token
        Hidden?>> Read(); }
        pub void Use<borrow T>(T t) where T : d . Private {}";
    let (sources, _) = load_sources("entry.lite", text.as_bytes(), &dir, true).unwrap();
    assert_eq!(sources.diagnostics.len(), 2, "{:?}", sources.diagnostics);
    for (d, name) in sources.diagnostics.iter().zip(["Hidden", "Private"]) {
        let start = text.rfind(name).unwrap();
        assert_eq!(d.code, "E0604");
        assert_eq!(d.primary, Span::new(start, start + name.len()));
        assert_eq!(d.related[0].0.file, 1);
    }
}

#[test]
fn embedded_platform_declarations_require_origin_and_signature() {
    for name in ["std.fs", "std.env", "std.path"] {
        let (sources, p) = load(name, true).unwrap();
        assert!(sources.diagnostics.is_empty(), "{:?}", sources.diagnostics);
        assert!(
            p.functions
                .iter()
                .any(|f| crate::platform::binding(f).is_some())
        );
        let spoof = format!("{name}.lite");
        let (sources, _) = load_sources(
            &spoof,
            standard(name).unwrap().as_bytes(),
            &Memory::default(),
            true,
        )
        .unwrap();
        assert!(
            sources
                .diagnostics
                .iter()
                .any(|d| d.code == "E0604" && d.primary.file == 0)
        );
    }
}

fn project_snapshot(rows: &[(&str, &str, &str)]) -> crate::workspace::Snapshot {
    use crate::workspace::{Input, Request, Snapshot};
    let mut snapshot = Snapshot {
        request: Request {
            project: true,
            all: true,
            ..Request::default()
        },
        root: Default::default(),
        manifest: None,
        selected: vec!["app".into(), "bad".into()],
        targets: BTreeMap::from([
            ("app".into(), "cmd.app".into()),
            ("bad".into(), "bad".into()),
        ]),
        files: vec![],
        diagnostics: vec![],
        fingerprint: String::new(),
        truncated: false,
    };
    for (id, &(module, file, text)) in rows.iter().enumerate() {
        let parsed = parser::recover(text, id);
        snapshot.diagnostics.extend(parsed.diagnostics);
        snapshot.files.push(Input {
            path: format!("src/{}/{file}.lite", module.replace('.', "/")),
            module: module.into(),
            targets: vec![if module == "bad" { "bad" } else { "app" }.into()],
            bytes: text.as_bytes().to_vec(),
            text: text.into(),
            tree: parsed.program,
            fingerprint: String::new(),
            embedded: false,
            invalid: false,
        });
    }
    snapshot
}

#[test]
fn assembly_keeps_union_file_ids_and_file_local_aliases() {
    let snapshot = project_snapshot(&[
        ("a.lib", "item", "type Item {int Value;}"),
        ("a.lib", "read", "pub int Value() {return Item(21).Value;}"),
        ("bad", "main", "int Main() {return 1 + ;}"),
        (
            "cmd.app",
            "helper",
            "import a.lib as dep; int Helper(){return dep.Value();}",
        ),
        (
            "cmd.app",
            "main",
            "import z.lib as dep; int Main(){return dep.Value()+Helper();}",
        ),
        ("z.lib", "read", "pub int Value(){return 21;}"),
    ]);
    let (sources, p) = assemble(&snapshot, "app");
    assert_eq!(sources.entry_file, 3);
    assert!(sources.diagnostics.is_empty(), "{:?}", sources.diagnostics);
    assert_eq!(sources.files.len(), snapshot.files.len());
    for (id, file) in snapshot.files.iter().enumerate() {
        assert_eq!(sources.files[id].path, file.path);
        assert_eq!(p.modules[&id], file.module);
    }
    assert_eq!(p.aliases.len(), 2);
    assert_eq!(p.types[0].name.text, "a$lib$Item");
    assert_eq!(
        p.functions
            .iter()
            .map(|f| (f.name.text.as_str(), f.name.span.file))
            .collect::<Vec<_>>(),
        [
            ("a$lib$Value", 1),
            ("Helper", 3),
            ("Main", 4),
            ("z$lib$Value", 5)
        ]
    );
    for (f, expected) in [
        (&p.functions[1], "a$lib$Value"),
        (&p.functions[2], "z$lib$Value"),
    ] {
        let StmtKind::Return(Some(expr)) = &f.body[0].kind else {
            panic!()
        };
        let ExprKind::Call(name, _) = (match &expr.kind {
            ExprKind::Binary(_, left, _) => &left.kind,
            kind => kind,
        }) else {
            panic!()
        };
        assert!(matches!(&name.kind, ExprKind::Name(n) if n.text == expected));
    }
    assert_eq!(snapshot.files[0].tree.types[0].name.text, "Item");
    let (other, p) = assemble(&snapshot, "bad");
    assert_eq!(other.diagnostics.len(), 1);
    assert_eq!(other.diagnostics[0].primary.file, 2);
    assert_eq!(p.functions.len(), 1);
    assert_eq!(p.functions[0].name.span.file, 2);
}

#[test]
fn cross_file_conflicts_keep_first_declaration_and_report_import_site() {
    let snapshot = project_snapshot(&[
        ("cmd.app", "a", "int F(){ return 1; } type F {}"),
        ("cmd.app", "b", "interface F {int Get();}"),
        ("cmd.app", "c", "import util as F; int Main(){return 0;}"),
        ("util", "a", ""),
    ]);
    let (sources, _) = assemble(&snapshot, "app");
    assert_eq!(sources.diagnostics.len(), 3, "{:?}", sources.diagnostics);
    for (i, d) in sources.diagnostics.iter().enumerate() {
        assert_eq!(d.code, if i == 2 { "E0602" } else { "E0101" });
        assert_eq!(snapshot.text(d.primary), "F");
        assert_eq!(d.primary.file, i);
        assert_eq!(d.related[0].0, Span::new(4, 5));
    }
}

#[test]
fn damaged_dependency_does_not_invent_private_declarations() {
    let snapshot = project_snapshot(&[
        (
            "cmd.app",
            "main",
            "import dep; int Main() {return dep.Read();}",
        ),
        ("dep", "bad", "pub int () {}"),
    ]);
    let (sources, _) = assemble(&snapshot, "app");
    assert!(!sources.diagnostics.is_empty());
    assert!(
        sources
            .diagnostics
            .iter()
            .all(|d| d.primary.file == 1 && d.code != "E0604")
    );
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
fn generic_signatures_and_lambda_scopes_survive_file_mode_lowering() {
    let dir = files(&[
        (
            "model",
            "pub type Item {} pub type Fault {} pub interface Sink<T> { void Add(T x); }",
        ),
        (
            "worker",
            "import model as m;
            pub interface Reader<T> where T : m.Sink<m.Item> { T Read(T value); }
            pub type U {}
            pub type Box<T> : m.Sink<T> {
                pub U Map<U>(U arg, borrow fn(T) -> U throws m.Fault f) where U : m.Sink<T> {
                    let fn: fn(m.Item) -> U = [arg] x => arg.Get<m.Item, T>(x);
                    return arg;
                }
                pub U Next(U item) { return item; }
            }
            int x() { return 1; }
            void Run(int n) {
                Run([n] (x) => { let copy: int = x; return copy + n; }, x());
            }",
        ),
    ]);
    let (sources, p) = load_sources("app.lite", b"import worker;", &dir, true).unwrap();
    assert!(sources.diagnostics.is_empty(), "{:?}", sources.diagnostics);
    let t = Ty::Param("T".into());
    let u = Ty::Param("U".into());
    let item = Ty::Named("model$Item".into());
    let reader = &p.interfaces[0];
    assert_eq!(reader.methods[0].ret.ty, t);
    assert_eq!(reader.methods[0].params[0].ty.ty, t);
    let bound = &reader.constraints[0].bounds[0];
    assert_eq!(bound.text, "model$Sink");
    assert_eq!(bound.args[0].ty, item);
    let owner = p
        .types
        .iter()
        .find(|d| d.name.text == "worker$Box")
        .unwrap();
    let map = &owner.methods[0];
    for bound in [&owner.implements[0], &map.constraints[0].bounds[0]] {
        assert_eq!(bound.text, "model$Sink");
        assert_eq!(bound.args[0].ty, t);
    }
    assert_eq!(map.ret.ty, u);
    assert_eq!(owner.methods[1].ret.ty, Ty::Named("worker$U".into()));
    let Ty::Function(callback) = &map.params[1].ty.ty else {
        panic!()
    };
    assert_eq!(callback.params, [(Mode::Read, t.clone())]);
    assert_eq!(callback.ret, u);
    assert_eq!(callback.throws, Some(Ty::Named("model$Fault".into())));
    let StmtKind::Bind {
        annotation: Some(annotation),
        init,
        ..
    } = &map.body[0].kind
    else {
        panic!()
    };
    let Ty::Function(local) = &annotation.ty else {
        panic!()
    };
    assert_eq!(local.params, [(Mode::Read, item.clone())]);
    assert_eq!(local.ret, u);
    let ExprKind::Lambda(lambda) = &init.kind else {
        panic!()
    };
    assert_eq!(lambda.captures[0].name.text, "arg");
    let LambdaBody::Expr(body) = &lambda.body else {
        panic!()
    };
    let ExprKind::Call(callee, actual) = &body.kind else {
        panic!()
    };
    let ExprKind::Generic(member, args) = &callee.kind else {
        panic!()
    };
    assert_eq!(args[0].ty, item);
    assert_eq!(args[1].ty, t);
    let ExprKind::Member(base, method) = &member.kind else {
        panic!()
    };
    assert_eq!(method.text, "Get");
    assert!(matches!(&base.kind, ExprKind::Name(n) if n.text == "arg"));
    assert!(matches!(&actual[0].expr.kind, ExprKind::Name(n) if n.text == "x"));
    let StmtKind::Expr(call) = &p.functions[1].body[0].kind else {
        panic!()
    };
    let ExprKind::Call(_, args) = &call.kind else {
        panic!()
    };
    let ExprKind::Lambda(lambda) = &args[0].expr.kind else {
        panic!()
    };
    let LambdaBody::Block(body, _) = &lambda.body else {
        panic!()
    };
    let StmtKind::Bind { init, .. } = &body[0].kind else {
        panic!()
    };
    assert!(matches!(&init.kind, ExprKind::Name(n) if n.text == "x"));
    let StmtKind::Return(Some(result)) = &body[1].kind else {
        panic!()
    };
    let ExprKind::Binary(_, left, right) = &result.kind else {
        panic!()
    };
    assert!(matches!(&left.kind, ExprKind::Name(n) if n.text == "copy"));
    assert!(matches!(&right.kind, ExprKind::Name(n) if n.text == "n"));
    let ExprKind::Call(next, _) = &args[1].expr.kind else {
        panic!()
    };
    assert!(matches!(&next.kind, ExprKind::Name(n) if n.text == "worker$x"));
}

#[test]
fn private_type_uses_in_new_signatures_and_annotations_keep_exact_sites() {
    let dir = files(&[(
        "dep",
        "type Hidden {} pub interface Sink<T> { void Add(T x); }",
    )]);
    let text = "import dep as d; type Local {}
        pub interface Reader<T> where T : d.Sink<Local> { T Read(); }
        pub type Box<T> : d.Sink<d.Hidden> {
            pub void Call<U>(fn(d.Hidden) -> Local throws d.Hidden f) where U : d.Sink<Local> {
                let g: fn(Local) -> d.Hidden = f;
            }
        }";
    let (sources, _) = load_sources("app.lite", text.as_bytes(), &dir, true).unwrap();
    let mut expected: Vec<_> = text
        .match_indices("Hidden")
        .map(|(pos, _)| (pos, 1))
        .collect();
    // The local annotation can use its module's private type.
    expected.extend(
        text.match_indices("Local")
            .skip(1)
            .take(3)
            .map(|(pos, _)| (pos, 0)),
    );
    expected.sort();
    let actual = sources
        .diagnostics
        .iter()
        .map(|d| {
            assert_eq!(d.code, "E0604");
            assert_eq!(d.related[0].1, "private_declaration");
            let original = d.related[0].0;
            assert_eq!(
                &text[d.primary.start..d.primary.end],
                &sources.files[original.file].text[original.start..original.end]
            );
            (d.primary.start, original.file)
        })
        .collect::<Vec<_>>();
    assert_eq!(actual, expected);
}

#[test]
fn discarded_callback_argument_cannot_steal_a_private_siblings_site() {
    let dir = files(&[("dep", "type Secret {}")]);
    let source = "import dep; void Run(fn(int dep.Secret, dep.Secret) -> int f) {}";
    let (sources, _) = load_sources("app.lite", source.as_bytes(), &dir, true).unwrap();
    let errors = &sources.diagnostics;
    assert_eq!(errors.len(), 2, "{errors:?}");
    assert_eq!(errors[0].code, "E0005");
    assert_eq!(errors[0].recovery, Some("synchronize"));
    assert_eq!(errors[1].code, "E0604");
    let pos = source.rfind("Secret").unwrap();
    assert_eq!(errors[1].primary, Span::new(pos, pos + "Secret".len()));
    assert_eq!(errors[1].related[0].0.file, 1);
}

#[test]
fn invalid_callback_slot_preserves_later_private_type_sites() {
    let dir = files(&[("dep", "type Secret {}")]);
    let source = "import dep; void Run<T>(fn(T<dep.Secret>, dep.Secret) -> dep.Secret f) {}";
    let (sources, _) = load_sources("app.lite", source.as_bytes(), &dir, true).unwrap();
    let errors = &sources.diagnostics;
    assert_eq!(errors.len(), 4, "{errors:?}");
    assert_eq!(errors[0].code, "E1001");
    assert_eq!(errors[0].primary.start, source.find("T<").unwrap());
    for (d, (pos, name)) in errors[1..].iter().zip(source.match_indices("Secret")) {
        assert_eq!(d.code, "E0604");
        assert_eq!(d.primary, Span::new(pos, pos + name.len()));
        assert_eq!(d.related[0].0.file, 1);
    }
}

#[test]
fn method_parameters_reject_owner_and_import_collisions() {
    let dir = files(&[("dep", "pub type Item {}")]);
    let source = "import dep as D; type Box<T> { T Id<T>(T x) { return x; } void Run<D>() {} }";
    let (sources, _) = load_sources("app.lite", source.as_bytes(), &dir, true).unwrap();
    assert_eq!(sources.diagnostics.len(), 2, "{:?}", sources.diagnostics);
    for (d, name) in sources.diagnostics.iter().zip(["T", "D"]) {
        assert_eq!(d.code, "E1001");
        assert_eq!(
            d.primary.start,
            source.rfind(&format!("<{name}>")).unwrap() + 1
        );
        assert_eq!(d.related[0].0.start, source.find(name).unwrap());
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
