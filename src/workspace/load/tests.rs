use super::*;
use std::fs;
use std::sync::atomic::{AtomicUsize, Ordering};

struct Case(PathBuf);
impl Case {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::current_exe().unwrap();
        loop {
            let id = NEXT.fetch_add(1, Ordering::Relaxed);
            let root = dir
                .parent()
                .unwrap()
                .join(format!("加载 甲-{}-{id}", std::process::id()));
            match fs::create_dir(&root) {
                Ok(()) => return Self(root),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => panic!("{e}"),
            }
        }
    }

    fn write(&self, path: &str, bytes: impl AsRef<[u8]>) {
        let path = self.0.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, bytes).unwrap();
    }

    fn request(&self, file: &str) -> Request {
        Request {
            entry: self.0.join(file).to_str().unwrap().into(),
            project: file == "lite.toml",
            ..Request::default()
        }
    }
}

impl Drop for Case {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

const PROJECT: &str = "\u{feff}# 测试\r\n[targets]\r\nz=\"app.z\"\r\na=\"app.a\" # 注释\r\n[project]\r\nsource\t = \"lib/src\"\r\nname=\"demo_2\"";
const A: &str = "lib/src/app/a/主 文件.lite";
const Z: &str = "lib/src/app/z/z.lite";
const SHARED: &str = "lib/src/aa/Z.lite";

#[test]
fn target_alias_changes_relocate_generic_types_and_lambda_bindings() {
    let case = Case::new();
    case.write("lite.toml", PROJECT);
    let library = "pub type Item {} pub interface Sink<T> { void Add(T value); }";
    case.write(SHARED, library);
    case.write("lib/src/bb/Z.lite", library.replace("pub type", "type"));
    let code = "import aa as m;
        interface Reader<T> where T : m.Sink<m.Item> { T Read(); }
        type Box<T> : m.Sink<T> { void Add(T value) {} }
        int Main() {
            var total = 0;
            let f: fn(m.Item) -> int = [mut total] (x) => { total += 1; return total; };
            return total;
        }";
    case.write(A, code);
    case.write(Z, code);
    let mut req = case.request("lite.toml");
    req.all = true;
    let original = snapshot(&req, &Overlay::new()).unwrap();
    assert!(crate::names::bind(&original).diagnostics.is_empty());
    assert_eq!(original.files[0].targets, ["a", "z"]);
    let overlay = Overlay::from([(
        A.into(),
        code.replace("import aa", "import bb").into_bytes(),
    )]);
    let changed = snapshot(&req, &overlay).unwrap();
    let index = crate::names::bind(&changed);
    assert_eq!(changed.files.len(), 4);
    assert_eq!(index.diagnostics.len(), 2, "{:?}", index.diagnostics);
    for (target, file, module) in [("a", A, "bb"), ("z", Z, "aa")] {
        let id = changed.file(file).unwrap();
        let tree = &changed.files[id].tree;
        let interface = &tree.interfaces[0];
        let clause = &interface.constraints[0];
        let bound = &clause.bounds[0];
        let implementation = &tree.types[0].implements[0];
        let StmtKind::Bind {
            annotation: Some(ty),
            init,
            ..
        } = &tree.functions[0].body[1].kind
        else {
            panic!()
        };
        let ExprKind::Lambda(lambda) = &init.kind else {
            panic!()
        };
        let LambdaBody::Block(body, block) = &lambda.body else {
            panic!()
        };
        for (span, spelling) in [
            (interface.type_params[0].span, "T"),
            (clause.parameter.span, "T"),
            (clause.span, "where T : m.Sink<m.Item>"),
            (bound.name.span, "m.Sink"),
            (bound.full_span, "m.Sink<m.Item>"),
            (bound.args[0].span, "m.Item"),
            (implementation.full_span, "m.Sink<T>"),
            (implementation.args[0].span, "T"),
            (ty.span, "fn(m.Item) -> int"),
            (lambda.captures[0].span, "mut total"),
            (lambda.captures[0].name.span, "total"),
            (lambda.params[0].span, "x"),
            (lambda.params[0].name.span, "x"),
            (*block, "{ total += 1; return total; }"),
            (body[0].span, "total += 1;"),
        ] {
            assert_eq!(span.file, id);
            assert_eq!(changed.text(span), spelling);
        }
        let (sources, program) = crate::project::assemble(&changed, target);
        let reader = program
            .interfaces
            .iter()
            .find(|i| i.name.text == "Reader")
            .unwrap();
        let actual = &reader.constraints[0].bounds[0];
        assert_eq!(actual.text, format!("{module}$Sink"));
        assert_eq!(actual.args[0].ty, Ty::Named(format!("{module}$Item")));
        assert_eq!(sources.diagnostics.len(), if target == "a" { 2 } else { 0 });
        for d in &sources.diagnostics {
            assert_eq!(d.code, "E0604");
            assert_eq!(d.primary.file, id);
            assert_eq!(changed.text(d.primary), "Item");
            assert_eq!(changed.files[d.related[0].0.file].module, module);
            assert!(
                index
                    .diagnostics
                    .iter()
                    .any(|other| other.primary == d.primary && other.related == d.related)
            );
        }
    }
}

#[test]
fn union_id_is_shared_by_all_targets_and_every_span_in_a_file() {
    let case = Case::new();
    case.write("lite.toml", PROJECT);
    case.write(A, "import aa as util; int Main() { return util.F(42) }");
    case.write(Z, "import aa; int Main() { return aa.F(0); }");
    case.write(SHARED, "pub int F(int x){return x;}");
    case.write("lib/src/aa/a.lite", "");
    case.write("lib/src/aa/bad.LITE", [0xff]);
    case.write("lib/src/aa/child/bad.lite", [0xff]);
    let mut req = case.request("lite.toml");
    assert!(snapshot(&req, &Overlay::new()).is_err());
    req.all = true;
    let s = snapshot(&req, &Overlay::new()).unwrap();
    assert_eq!(s.manifest.as_deref(), Some(PROJECT.as_bytes()));
    assert_eq!(s.selected, ["a", "z"]);
    assert_eq!(
        s.files.iter().map(|f| f.path.as_str()).collect::<Vec<_>>(),
        [SHARED, "lib/src/aa/a.lite", A, Z]
    );
    assert_eq!(s.files[0].targets, ["a", "z"]);
    assert_eq!(s.files[3].targets, ["z"]);
    let tree = &s.files[2].tree;
    let import = tree.imports[0].span;
    assert_eq!(import.file, 2);
    assert_eq!(s.text(tree.aliases[&import].span), "util");
    let f = &tree.functions[0];
    assert_eq!(f.ret.span.file, 2);
    let StmtKind::Return(Some(value)) = &f.body[0].kind else {
        panic!()
    };
    let ExprKind::Call(callee, args) = &value.kind else {
        panic!()
    };
    assert_eq!(s.text(callee.span), "util.F");
    assert_eq!(s.text(args[0].expr.span), "42");
    assert_eq!(s.diagnostics.len(), 1);
    let d = &s.diagnostics[0];
    assert_eq!(d.primary.file, 2);
    assert_eq!(d.inserted.as_ref().unwrap().0.file, 2);
    assert_eq!(d.related[0].0.file, 2);
    assert_eq!(d.fixes[0].edits[0].0.file, 2);
    req.target = Some("z".into());
    assert!(snapshot(&req, &Overlay::new()).is_err());
    req.all = false;
    let single = snapshot(&req, &Overlay::new()).unwrap();
    assert!(single.diagnostics.is_empty());
    assert_eq!(single.files.len(), 3);
    assert_eq!(single.files[0].targets, ["z"]);
    assert_ne!(s.fingerprint, single.fingerprint);
}

#[test]
fn manifest_errors_reference_original_bytes() {
    for line in [
        "[project]",
        "source=\"src/..\"",
        "name='hello'",
        "name=\"a\" extra",
        "name=\"a\\b\"",
        "name=\"甲\"",
        "extra=\"x\"",
        "name=\"abc\"\r",
    ] {
        let text = format!("{PROJECT}\r\n{line}");
        let message = manifest::parse("lite.toml", text.as_bytes()).err().unwrap();
        let site = Snapshot::manifest_location(&message).unwrap();
        assert_eq!(site["start"], PROJECT.len() + 2);
        assert_eq!(site["end"], text.len());
    }
    let mut bytes = PROJECT.as_bytes().to_owned();
    bytes.extend_from_slice(b"#\xf0\x9f");
    let message = manifest::parse("lite.toml", &bytes).err().unwrap();
    let site = Snapshot::manifest_location(&message).unwrap();
    assert_eq!(site["start"], PROJECT.len() + 1);
    assert_eq!(site["end"], bytes.len());
}

#[test]
fn cycle_and_missing_edges_survive_diamond_and_encoding_failure() {
    let case = Case::new();
    case.write("lite.toml", PROJECT);
    case.write(A, "import aa; import bb; import gone; import std.nope;");
    case.write(SHARED, "import base;");
    case.write("lib/src/bb/b.lite", "import base;");
    case.write("lib/src/base/a.lite", "import aa;");
    case.write(
        "lib/src/base/b.lite",
        b"import missing as fake; pub type Item {}\xff;",
    );
    case.write("lib/src/Gone/wrong.lite", "");
    let mut req = case.request("lite.toml");
    req.target = Some("a".into());
    let s = snapshot(&req, &Overlay::new()).unwrap();
    assert_eq!(s.files.len(), 5);
    let d = s.diagnostics.iter().find(|d| d.code == "E0603").unwrap();
    assert_eq!(s.text(d.primary), "aa");
    assert_eq!(d.related.len(), 1);
    assert_eq!(s.files[d.related[0].0.file].path, SHARED);
    assert_eq!(s.text(d.related[0].0), "base");
    assert_eq!(
        s.diagnostics.iter().filter(|d| d.code == "E0601").count(),
        2
    );
    let damaged = s
        .files
        .iter()
        .find(|f| f.path == "lib/src/base/b.lite")
        .unwrap();
    assert!(damaged.invalid);
    assert!(damaged.tree.imports.is_empty());
    assert!(damaged.tree.types.is_empty());
    assert!(damaged.tree.aliases.is_empty());
    assert_eq!(s.diagnostics.len(), 4);
}

#[test]
fn snapshot_tracks_identity_missing_modules_members_options_and_effective_bytes() {
    let case = Case::new();
    case.write("lite.toml", PROJECT);
    case.write(A, "import aa;");
    let mut req = case.request("lite.toml");
    req.target = Some("a".into());
    let load = |request: &Request| snapshot(request, &Overlay::new()).unwrap().fingerprint;
    let missing = load(&req);
    case.write("lib/src/app/a/other.txt", "");
    assert_eq!(missing, load(&req));
    case.write(SHARED, "");
    let found = load(&req);
    assert_ne!(missing, found);
    case.write("lib/src/aa/next.lite", "");
    let added = load(&req);
    assert_ne!(found, added);
    fs::rename(case.0.join(SHARED), case.0.join("old")).unwrap();
    case.write(SHARED, "");
    let replaced = load(&req);
    assert_ne!(added, replaced);
    req.no_gc = true;
    assert_ne!(replaced, load(&req));
    let edited = snapshot(&req, &Overlay::from([(SHARED.into(), b"// edit".to_vec())])).unwrap();
    assert_eq!(fs::read(case.0.join(SHARED)).unwrap(), b"");
    assert_ne!(edited.fingerprint, load(&req));
    case.write(SHARED, "// edit");
    assert_eq!(edited.fingerprint, load(&req));
    fs::hard_link(case.0.join(A), case.0.join("copy.lite")).unwrap();
    assert!(snapshot(&req, &Overlay::from([(A.into(), vec![])])).is_err());
}

#[test]
fn file_root_and_standard_module_are_distinct_and_only_users_can_be_overlaid() {
    let case = Case::new();
    case.write("std.io.lite", "import std.io; import aa;");
    case.write("aa.lite", "");
    case.write("lite.toml", "invalid");
    let req = case.request("std.io.lite");
    let s = snapshot(&req, &Overlay::new()).unwrap();
    assert!(!s.files[0].embedded);
    assert_eq!(s.files[0].module, "std.io.lite");
    let std = &s.files[s.file("std.io").unwrap()];
    assert!(std.embedded);
    assert_eq!(std.text, standard("std.io").unwrap());
    assert!(s.files.iter().all(|f| f.targets == ["std.io.lite"]));
    for path in [
        "std.io",
        "lite.toml",
        "missing.lite",
        "../aa.lite",
        "./aa.lite",
        "AA.lite",
    ] {
        assert!(snapshot(&req, &Overlay::from([(path.into(), vec![])])).is_err());
    }
    let std_req = Request {
        entry: "std.io".into(),
        api: true,
        ..Request::default()
    };
    let api = snapshot(&std_req, &Overlay::new()).unwrap();
    assert!(api.files[0].embedded);
    assert_eq!(api.files[0].module, "std.io");
    case.write("std.io.lite.lite", "// distinct");
    let extra = snapshot(&case.request("std.io.lite.lite"), &Overlay::new()).unwrap();
    assert_eq!(extra.files[0].text, "// distinct");
}

#[test]
fn read_limit_accepts_exact_eof_and_rejects_one_more_byte_even_with_overlay() {
    let case = Case::new();
    let file = case.0.join("main.lite");
    fs::File::create(&file)
        .unwrap()
        .set_len(disk::LIMIT as u64)
        .unwrap();
    let root = case.0.canonicalize().unwrap();
    let mut disk = Disk::new(&root);
    assert_eq!(disk.read("main.lite").unwrap().len(), disk::LIMIT);
    fs::File::create(&file)
        .unwrap()
        .set_len(disk::LIMIT as u64 + 1)
        .unwrap();
    let overlay = Overlay::from([("main.lite".into(), vec![])]);
    let error = snapshot(&case.request("main.lite"), &overlay).unwrap_err();
    assert!(error.contains("64 MiB"), "{error}");
}

#[test]
fn project_checks_case_of_source_and_entry_and_does_not_load_unselected_roots() {
    let case = Case::new();
    case.write("lite.toml", PROJECT);
    case.write("Lib/src/app/a/main.lite", "");
    let mut req = case.request("lite.toml");
    req.target = Some("a".into());
    assert!(snapshot(&req, &Overlay::new()).is_err());
    case.write("lite.toml", PROJECT.replace("lib/src", "real/src"));
    case.write("real/src/app/A/main.lite", "");
    assert!(snapshot(&req, &Overlay::new()).is_err());
    case.write("lite.toml", PROJECT.replace("lib/src", "final/src"));
    case.write("final/src/app/a/main.lite", "");
    let s = snapshot(&req, &Overlay::new()).unwrap();
    assert_eq!(s.selected, ["a"]);
    assert_eq!(s.targets["z"], "app.z");
    assert_eq!(s.files.len(), 1);
    req.target = Some("missing".into());
    assert!(snapshot(&req, &Overlay::new()).is_err());
}
