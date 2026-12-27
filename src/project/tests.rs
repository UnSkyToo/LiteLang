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
    match load_sources("root.lite", entry.as_bytes(), dir, false).unwrap_err() {
        ProjectError::Source(sources, errors) => (sources, errors.into_iter().next().unwrap()),
        other => panic!("{other:?}"),
    }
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
        "pub type Outer { Hidden X; }",
        "pub enum Failure { Bad(Hidden) }",
        "pub void F() throws Hidden {}",
        "pub type Outer { Hidden F(){return Hidden();} }",
    ] {
        let (_, d) = load_error(&format!("type Hidden {{}} {signature}"), &Memory::default());
        assert_eq!(d.code, "E0604");
        assert_eq!(d.related[0].1, "private_declaration");
    }
}
