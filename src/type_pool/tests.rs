use super::*;
use crate::{
    analysis::{Analysis, analyze},
    workspace::{Overlay, Request},
};
use std::{
    collections::HashSet,
    hash::{BuildHasherDefault, Hasher},
};

const MAIN: &str = "main.lite";

fn sample(case: &str) -> Analysis {
    let request = Request {
        entry: format!("tests/checker/hand/{case}/main.lite"),
        no_gc: true,
        ..Request::default()
    };
    analyze(&request, &Overlay::new()).unwrap()
}

fn fixture(src: &str) -> Analysis {
    let request = Request {
        entry: "tests/checker/hand/box/main.lite".into(),
        ..Request::default()
    };
    analyze(
        &request,
        &Overlay::from([(MAIN.into(), src.as_bytes().to_vec())]),
    )
    .unwrap()
}

fn operand<'a>(a: &'a Analysis, text: &str) -> (&'a Body, OperandId, &'a Operand) {
    a.types
        .bodies(MAIN)
        .find_map(|(_, b)| {
            b.operands()
                .find(|(_, v)| a.snapshot.text(v.site) == text)
                .map(|(id, v)| (b, id, v))
        })
        .unwrap()
}

fn builtin(pool: &TypePool, id: TypeId) -> &'static str {
    let Some(TypeKey::Applied(Definition::Builtin(name), _)) = pool.resolve(id) else {
        panic!("not a builtin: {:?}", pool.resolve(id));
    };
    name
}

#[test]
fn independent_bodies_and_snapshots_retain_only_supported_conclusions() {
    for case in ["box", "box_other"] {
        let a = sample(case);
        let ok = case == "box";
        assert_eq!(a.ok(), ok, "{:?}", a.diagnostics);
        assert_eq!(a.types.instances(MAIN).is_some(), ok);
        if !ok {
            assert_eq!(a.diagnostics[0].primary, Span::new(85, 89));
            assert_eq!(a.diagnostics[0].code, "E0104");
            assert!(a.checked.is_empty());
            let (_, id, _) = operand(&a, "true");
            assert_eq!(a.operand_status(MAIN, id), Some(Status::Error));
        }
        let (body, id, v) = operand(&a, "box.Get()");
        assert_eq!(v.site, Span::new(148, 157));
        assert_eq!(a.operand_status(MAIN, id), Some(Status::Known));
        assert_eq!(a.operand_result(MAIN, id), v.expected);
        assert_eq!(builtin(&a.types, v.actual.unwrap()), "byte");
        assert_eq!(builtin(&a.types, v.expected.unwrap()), "int");
        assert_eq!(body.conversion(id), Some(Conversion::NumericWidening));
        let call = body.call(id).unwrap();
        assert_eq!(call.declaration, Some(Span::new(33, 36)));
        assert_eq!(call.receiver_mode, Some(Mode::Read));
        let (owner, method) = body.substitution(id).unwrap();
        assert_eq!(a.types.arguments(owner).unwrap(), [v.actual.unwrap()]);
        assert!(a.types.arguments(method).unwrap().is_empty());
        assert!(
            a.types
                .bodies(MAIN)
                .filter(|(other, _)| *other != id.body())
                .all(|(_, other)| other.operand(id).is_none())
        );
        assert!(a.operand_status("elsewhere", id).is_none());
    }
    let broken = sample("box_args");
    assert_eq!(broken.diagnostics[0].code, "E0109");
    let (body, id, _) = operand(&broken, "box.Get(1)");
    assert_eq!(broken.operand_status(MAIN, id), Some(Status::Error));
    assert_eq!(broken.operand_result(MAIN, id), None);
    assert_eq!(body.call(id).unwrap().declaration, Some(Span::new(33, 36)));
    assert!(body.conversion(id).is_none());
    assert!(broken.types.edges(MAIN).is_none());
    let missing = sample("box_dependent");
    let (b, key, v) = operand(&missing, "box.Get()");
    assert!(b.call(key).unwrap().declaration.is_none());
    assert!(v.actual.is_none());
    let changed = sample("box_receiver");
    assert!(changed.ok(), "{:?}", changed.diagnostics);
    let (new_body, new_id, new_v) = operand(&changed, "box.Get()");
    assert!(changed.operand_status(MAIN, id).is_none());
    assert!(new_body.call(new_id).unwrap().declaration.unwrap().start > 157);
    assert_eq!(builtin(&changed.types, new_v.actual.unwrap()), "int");
    assert_eq!(new_body.conversion(new_id), None);
}

#[test]
fn canonical_arguments_syntax_and_signature_keys() {
    let a = fixture(
        "type Box<T> { T Item; }
        mutable type Node { Shared<Node> Left; mut Shared<Node>? Right; }
        void Use(Box<int> a, List<int> b, Box<int> c, Box<string> d,
            Dictionary<int,string> e, Dictionary<string,int> f,
            int? g, Option<int> h, Option<int?> i,
            fn(int) -> int l, borrow fn(int) -> int m, borrow mut fn(int) -> int n,
            fn(mut int) -> int o, fn(int) -> int throws ByteError p) {}
        int Main() { return 0; }",
    );
    assert!(a.ok(), "{:?}", a.diagnostics);
    let pool = &a.types;
    let syntax = |text: &str| {
        pool.syntax_nodes(MAIN)
            .filter(|(_, s)| a.snapshot.text(s.site) == text)
            .map(|(id, s)| (id, s.ty.unwrap()))
            .collect::<Vec<_>>()
    };
    let ty = |text: &str| syntax(text)[0].1;
    let args = |text: &str| match pool.resolve(ty(text)).unwrap() {
        TypeKey::Applied(_, args) => *args,
        _ => panic!("expected application"),
    };
    let boxes = syntax("Box<int>");
    assert_eq!(boxes.len(), 2);
    assert_ne!(boxes[0].0, boxes[1].0);
    assert_eq!(boxes[0].1, boxes[1].1);
    assert_eq!(args("Box<int>"), args("List<int>"));
    assert_ne!(ty("Box<int>"), ty("List<int>"));
    assert_ne!(ty("Box<int>"), ty("Box<string>"));
    let ordered = args("Dictionary<int,string>");
    let swapped = args("Dictionary<string,int>");
    assert_ne!(ordered, swapped);
    let mut reversed = pool.arguments(swapped).unwrap();
    reversed.reverse();
    assert_eq!(pool.arguments(ordered).unwrap(), reversed);
    assert_eq!(ty("int?"), ty("Option<int>"));
    assert_ne!(ty("int?"), ty("Option<int?>"));
    assert!(matches!(
        pool.resolve(ty("Shared<Node>?")),
        Some(TypeKey::Shared { nullable: true, .. })
    ));
    assert_ne!(ty("Shared<Node>"), ty("Shared<Node>?"));
    assert_eq!(
        [
            "fn(int) -> int",
            "borrow fn(int) -> int",
            "borrow mut fn(int) -> int",
            "fn(mut int) -> int",
            "fn(int) -> int throws ByteError"
        ]
        .map(ty)
        .into_iter()
        .collect::<HashSet<_>>()
        .len(),
        5
    );
}

#[test]
fn same_inner_indices_do_not_grant_cross_pool_or_cross_target_access() {
    let checked = crate::check("int Main() { return 42; }", true).unwrap();
    let mut first = TypePool::default();
    let mut second = TypePool::default();
    for pool in [&mut first, &mut second] {
        pool.record("a", &checked.program, &checked.facts, Some(&checked.native));
        pool.record("b", &checked.program, &Facts::default(), None);
    }
    let (s, syntax) = first.syntax_nodes("a").next().unwrap();
    let t = syntax.ty.unwrap();
    let u = second.syntax_nodes("a").next().unwrap().1.ty.unwrap();
    assert_eq!(t.1, u.1);
    assert_ne!(t, u);
    assert!(first.resolve(u).is_none());
    assert!(first.resolve(TypeId(first.owner, u32::MAX)).is_none());
    assert!(second.syntax("a", s).is_none());
    assert!(first.syntax("b", s).is_none());
    assert!(first.append(first.empty(), u).is_none());
    assert!(first.append(second.empty(), t).is_none());
    assert!(first.arguments(second.empty()).is_none());
    assert!(first.arguments(TypeArgsId(first.owner, 1)).is_none());
    let (id, b) = first.bodies("a").next().unwrap();
    let (op, _) = b.operands().next().unwrap();
    assert!(second.body("a", id).is_none());
    assert!(first.body("b", id).is_none());
    assert!(
        first
            .bodies("b")
            .next()
            .unwrap()
            .1
            .operands()
            .next()
            .is_none()
    );
    assert!(second.bodies("a").next().unwrap().1.operand(op).is_none());
    let call = first.instances("a").unwrap()[0];
    assert!(second.instance("a", call).is_none());
    assert!(first.instance("b", call).is_none());
    assert_eq!(first.syntax_nodes("b").next().unwrap().1.ty, Some(t));
    assert_eq!(first.statistics()["types"], 1);
    assert_eq!(
        first.statistics()["type_hits"],
        second.statistics()["type_hits"]
    );
    assert!(first.types.hits > 0);
}

#[test]
fn equal_hashes_do_not_merge_keys() {
    #[derive(Default)]
    struct Collision;
    impl Hasher for Collision {
        fn write(&mut self, _: &[u8]) {}
        fn finish(&self) -> u64 {
            0
        }
    }
    let mut table = Table::<TypeKey, BuildHasherDefault<Collision>>::default();
    let args = TypePool::default().empty();
    let a = TypeKey::Applied(Definition::Record(Span::at(0, 10, 12)), args);
    let b = TypeKey::Applied(Definition::Record(Span::at(1, 10, 12)), args);
    assert_eq!(table.intern(a.clone()), 0);
    assert_eq!(table.intern(b), 1);
    assert_eq!(table.intern(a), 0);
    assert_eq!(table.hits, 1);
}

#[test]
fn exact_arguments_do_not_gain_a_value_conversion() {
    let a = fixture(
        "void Write(mut int i) { i = 3; }
        int Main() { var b = b'*'; Write(mut b); return 0; }",
    );
    assert!(a.diagnostics.iter().any(|d| d.code == "E0104"));
    let (body, id, v) = operand(&a, "b");
    assert_eq!(v.mode, Mode::Mut);
    assert_eq!(builtin(&a.types, v.actual.unwrap()), "byte");
    assert_eq!(builtin(&a.types, v.expected.unwrap()), "int");
    assert_eq!(body.conversion(id), None);
    assert_eq!(a.operand_result(MAIN, id), None);
}

#[test]
fn first_registrations_and_repeat_hits_have_separate_counts() {
    let mut src = String::new();
    for i in 0..1024 {
        src.push_str(&format!("type Item{i} {{}}\n"));
    }
    let deep = format!("{}int{}", "List<".repeat(24), ">".repeat(24));
    src.push_str(&format!("type Container {{ {deep} A; {deep} B; }}"));
    let p = crate::parser::parse(&src).unwrap();
    let mut pool = TypePool::default();
    pool.record("one", &p, &Facts::default(), None);
    let first = pool.statistics();
    assert_eq!(first["types"], 1024 + 1 + 24 + 1);
    assert_eq!(first["type_hits"], 25);
    assert_eq!(first["type_args"], 24);
    assert_eq!(first["type_args_hits"], 24);
    let ids = p
        .types
        .iter()
        .map(|t| pool.declaration("one", t.name.span).unwrap())
        .collect::<HashSet<_>>();
    assert_eq!(ids.len(), 1025);
    pool.record("two", &p, &Facts::default(), None);
    let repeated = pool.statistics();
    assert_eq!(first["types"], repeated["types"]);
    assert_eq!(repeated["type_hits"], 25 + 1025 + 50);
    assert_eq!(repeated["type_args_hits"], 72);
    assert!(repeated["type_hit_rate"].as_f64().unwrap() > 0.5);
}

#[test]
fn builtins_and_same_spelling_in_distinct_modules() {
    struct Files;
    impl crate::project::Provider for Files {
        fn sibling(&self, _: &str) -> std::io::Result<Vec<u8>> {
            Ok(b"pub type Id { pub int Value; pub constructor; }".to_vec())
        }
    }
    let src = b"import left as item; import right;
        int Read(item.Id x, right.Id y){return x.Value+y.Value;}
        int Main(){return Read(item.Id(20),right.Id(22));}";
    let p = crate::check_sources(MAIN, src, &Files, false, true).unwrap();
    let mut pool = TypePool::default();
    pool.record(MAIN, &p.program, &p.facts, Some(&p.native));
    let ids = pool
        .syntax_nodes(MAIN)
        .filter_map(|(_, s)| {
            let id = s.ty?;
            matches!(
                pool.resolve(id),
                Some(TypeKey::Applied(Definition::Record(_), _))
            )
            .then_some(id)
        })
        .collect::<HashSet<_>>();
    assert_eq!(ids.len(), 2);
}

#[test]
fn canonical_declarations_in_the_frozen_three_target_project() {
    let request = Request {
        entry: "tests/fixtures/v04/selfhost/lite.toml".into(),
        project: true,
        all: true,
        no_gc: true,
        ..Request::default()
    };
    let a = analyze(&request, &Overlay::new()).unwrap();
    assert!(a.ok(), "{:?}", a.diagnostics.first());
    let mut names = HashSet::new();
    let mut scanner = HashSet::new();
    let mut parameters = HashSet::new();
    for target in &a.snapshot.selected {
        for (_, s) in a.types.syntax_nodes(target) {
            let text = a.snapshot.text(s.site);
            let ty =
                s.ty.unwrap_or_else(|| panic!("missing type: {text} {:?}", s.site));
            match text {
                "Diagnostic" | "scanner.Diagnostic" | "ast.Diagnostic" => {
                    names.insert(ty);
                    if text == "scanner.Diagnostic"
                        || a.snapshot.files[s.site.file].module == "syntax.scanner"
                    {
                        scanner.insert(ty);
                    }
                }
                "P" => {
                    assert!(matches!(
                        a.types.resolve(ty),
                        Some(TypeKey::Parameter { .. })
                    ));
                    parameters.insert(ty);
                }
                _ => {}
            }
        }
        assert_eq!(
            a.types.instances(target).unwrap().len(),
            a.checked[target].native.instances.len()
        );
        let facts = &a.checked[target].facts;
        let mut actual = HashSet::new();
        let mut expected = HashSet::new();
        for (_, body) in a.types.bodies(target) {
            for (_, value) in body.operands() {
                if value.actual.is_some() {
                    actual.insert(value.site);
                }
                if value.expected.is_some() {
                    expected.insert(value.site);
                }
            }
        }
        for (table, recorded) in [(&facts.types, actual), (&facts.expected, expected)] {
            let missing = table.keys().find(|site| !recorded.contains(site));
            assert_eq!(
                missing,
                None,
                "{target}: {:?}",
                missing.map(|&s| a.snapshot.text(s))
            );
            assert_eq!(recorded.len(), table.len());
        }
    }
    assert_eq!(names.len(), 2);
    assert_eq!(scanner.len(), 1);
    assert_eq!(parameters.len(), 8);
    println!("{}", a.types.statistics());
}

#[test]
fn infinitely_expanding_instances_and_layouts_have_no_plan() {
    for source in [
        "int Grow<T>(T x){return Grow([x]);} int Main(){return Grow(1);}",
        "type Node { List<Node> Children; } int Main(){return 0;}",
    ] {
        let a = fixture(source);
        assert!(
            a.diagnostics.iter().any(|d| d.code == "E1003"),
            "{:?}",
            a.diagnostics
        );
        assert!(a.types.instances(MAIN).is_none());
        assert!(a.types.bodies(MAIN).next().is_some());
    }
}

#[test]
fn owner_and_method_instances_are_distinct_and_calls_share_instances() {
    let a = fixture(
        r#"type Box<T> { T Item; U Pick<U>(U x) { return x; } }
        int Main() {
            let a = Box<int>(1);
            let b = Box<string>("s");
            let flag = a.Pick(true);
            return a.Pick<int>(1) + a.Pick(2) + b.Pick(3);
        }"#,
    );
    assert!(a.ok(), "{:?}", a.diagnostics);
    let pool = &a.types;
    let keys = pool
        .instances(MAIN)
        .unwrap()
        .iter()
        .filter_map(|&id| {
            let key = pool.instance(MAIN, id)?;
            Some((key.owner?, key.arguments))
        })
        .collect::<Vec<_>>();
    assert_eq!(keys.len(), 3);
    assert_eq!(keys.iter().map(|k| k.0).collect::<HashSet<_>>().len(), 2);
    assert_eq!(keys.iter().map(|k| k.1).collect::<HashSet<_>>().len(), 2);
    let edges = pool.edges(MAIN).unwrap();
    assert_eq!(edges.len(), 4);
    let pick = |text: &str| {
        edges
            .iter()
            .find(|e| a.snapshot.text(e.site) == text)
            .unwrap()
            .callee
    };
    assert_eq!(pick("a.Pick<int>(1)"), pick("a.Pick(2)"));
    assert_ne!(pick("a.Pick(2)"), pick("b.Pick(3)"));
    assert_ne!(pick("a.Pick(2)"), pick("a.Pick(true)"));
}

#[test]
fn lambda_is_a_separate_body_with_parent_capture_and_two_argument_lists() {
    let a = sample("batch");
    assert!(a.ok(), "{:?}", a.diagnostics);
    let (_, lambda) = a
        .types
        .bodies(MAIN)
        .find(|(_, b)| b.parent.is_some())
        .unwrap();
    let parent = a.types.body(MAIN, lambda.parent.unwrap()).unwrap();
    assert_eq!(a.snapshot.text(parent.declaration), "Main");
    assert_eq!(lambda.captures.len(), 1);
    let capture = &lambda.captures[0];
    assert_eq!(capture.mode, Mode::Read);
    assert_eq!(a.snapshot.text(capture.definition), "limit");
    assert!(
        parent
            .locals
            .contains(&(capture.definition, capture.ty.unwrap()))
    );
    let (body, id, _) = operand(&a, "x >= limit");
    assert!(lambda.operand(id).is_some());
    assert!(parent.operand(id).is_none());
    assert_eq!(body.declaration, lambda.declaration);
    let (body, id, _) = operand(&a, "batch.ReportTo(mut total, [limit] (x) => x >= limit)");
    let (owner, method) = body.substitution(id).unwrap();
    assert_eq!(
        builtin(&a.types, a.types.arguments(owner).unwrap()[0]),
        "int"
    );
    let total = a.types.arguments(method).unwrap()[0];
    let Some(TypeKey::Applied(Definition::Record(site), _)) = a.types.resolve(total) else {
        panic!("expected concrete receiver");
    };
    assert_eq!(a.snapshot.text(*site), "Total");
}

#[test]
fn one_dispatch_edge_keeps_both_contracts() {
    for case in ["contracts_ab", "contracts_ba"] {
        let a = sample(case);
        assert!(a.ok(), "{:?}", a.diagnostics);
        let (body, id, v) = operand(&a, "x.Read()");
        let call = body.call(id).unwrap();
        assert!(call.declaration.is_none());
        assert_eq!(call.contracts.len(), 2);
        assert!(call.contracts[0] < call.contracts[1]);
        assert_eq!(
            a.types
                .edges(MAIN)
                .unwrap()
                .iter()
                .filter(|e| e.site == v.site)
                .count(),
            1
        );
    }
}
