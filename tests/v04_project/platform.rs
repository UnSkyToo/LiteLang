use super::*;

pub(super) const FILES: &str = include_str!("files.lite");
pub(super) const ARGS: &str = r#"
int Run(List<string> items) {
    print($"count {items.Count}");
    foreach (let item in items) { print($"{item.ByteLength} {item}"); }
    return 42;
}
int Main(List<string> args) { return Run(args); }"#;

// Use file mode for these checks too. Neither the current working directory
// nor the source provider is implicitly the directory containing the program.
impl Case {
    pub(super) fn file(&self, verb: &str, text: &str, flags: &[&str], code: i32) -> Value {
        fs::write(self.cwd.join("main.lite"), text).unwrap();
        let mut options = vec!["main.lite"];
        options.extend_from_slice(flags);
        self.cli(verb, &options, code)
    }
}

pub(super) fn effects(v: &Value, expected: &[&str]) {
    let mut actual: Vec<_> = array(&v["effects"])
        .iter()
        .map(|x| x.as_str().unwrap())
        .collect();
    actual.sort_unstable();
    assert_eq!(actual, expected, "{v}");
}

#[test]
fn a10_argument_effect_belongs_only_to_main_and_entry_signature_is_exact() {
    let case = Case::new(ANSWER);
    let api = case.file("api", ARGS, &["--no-gc"], 0);
    for name in ["Run", "Main"] {
        let sig = named(&api["functions"], name);
        assert_eq!(sig["io"], json!(["stdout"]));
        let labels = array(&sig["effects"]);
        assert_eq!(labels.contains(&json!("env.args")), name == "Main", "{sig}");
    }
    for param in [
        "string args",
        "List<int> args",
        "List<string> args, int n",
        "mut List<string> args",
    ] {
        let src = format!("int Main({param}) {{ return 0; }}");
        let v = case.file("check", &src, &[], 1);
        assert!(
            array(&v["diagnostics"])
                .iter()
                .any(|d| d["code"] == "E0102"),
            "{v}"
        );
    }
}

#[test]
fn a10_opaque_paths_and_only_reachable_operations_have_effects() {
    let case = Case::new(ANSWER);
    let api = case.file("api", FILES, &["--no-gc"], 0);
    let funcs = &api["functions"];
    for name in [
        "ErrorName",
        "PathFailure",
        "Kind",
        "Paths",
        "Read",
        "Inspect",
        "Main",
    ] {
        let f = named(funcs, name);
        for (tag, present) in [
            ("env.args", name == "Main"),
            ("env.cwd", name == "Main"),
            ("fs.list", matches!(name, "Read" | "Inspect" | "Main")),
            ("fs.read", matches!(name, "Read" | "Inspect" | "Main")),
        ] {
            assert_eq!(array(&f["effects"]).contains(&json!(tag)), present, "{f}");
        }
    }
    let pure = "import std.fs; import std.path; import std.env;
        path.Path Resolve(path.Path base, path.Path input) throws path.PathError {
            return path.Resolve(base,input)?;
        }
        int Main() { return 42; }";
    let api = case.file("api", pure, &["--no-gc"], 0);
    effects(named(&api["functions"], "Resolve"), &[]);
    effects(named(&api["functions"], "Main"), &[]);
    for (call, token) in [
        ("path.Path(\"x\")", "Path"),
        ("path.RawParse(\"x\")", "RawParse"),
    ] {
        let src = format!("import std.path; int Main() {{ let p = {call}; return 0; }}");
        let v = case.file("check", &src, &[], 1);
        diagnostic(&v, &["E0604"], site("main.lite", &src, token));
    }
}

pub(super) const PROVIDERS: &str = r#"
import std.fs;
import std.path;
interface Source { string Read(); }
type Memory : Source {
    string Text;
    pub string Read() { return this.Text; }
}
type Disk : Source {
    string File;
    pub string Read() {
        let found = match (path.Parse(".")) {
            Ok(dir) => match (fs.ReadDir(dir)) {
                Ok(entries) => {
                    var present = false;
                    foreach (let entry in entries) {
                        if (entry.Name == this.File) { present = true; }
                    }
                    yield present;
                },
                Err(_) => false
            },
            Err(_) => false
        };
        if (!found) { return "missing"; }
        return match (path.Parse(this.File)) {
            Ok(file) => match (fs.ReadUtf8(file, 32)) {
                Ok(text) => text, Err(_) => "failed"
            },
            Err(_) => "bad"
        };
    }
}
string Load<borrow S>(S source) where S : Source { return source.Read(); }
int FromMemory() { if (Load(Memory("甲42")) == "甲42") { return 42; } return 1; }
int FromDisk() { if (Load(Disk("源 文件.txt")) == "甲42") { return 42; } return 1; }
int Main() { return FromMemory(); }
"#;

#[test]
fn a11_effects_follow_the_selected_implementation_not_every_implementer() {
    let case = Case::new(ANSWER);
    for (entry, tags) in [
        ("FromMemory", &[][..]),
        ("FromDisk", &["fs.list", "fs.read"][..]),
    ] {
        let text = PROVIDERS.replace("return FromMemory();", &format!("return {entry}();"));
        let api = case.file("api", &text, &["--no-gc"], 0);
        let f = &api["functions"];
        // Only reachable instantiations must have concrete summaries.
        for name in [entry, "Main"] {
            effects(named(f, name), tags);
            assert_eq!(named(f, name)["conditional_effects"], json!([]));
        }
        let generic = named(f, "Load");
        assert!(
            !array(&generic["conditional_effects"]).is_empty(),
            "{generic}"
        );
        let report = case.file("check", &text, &["--no-gc"], 0);
        effects(&report, tags);
        assert_eq!(report["io"], json!([]));
        assert_eq!(report["requires_gc"], false);
    }
}

pub(super) const HEAP: &str = r#"
mutable type Node { int Id; mut Shared<Node>? Next; }
interface Factory { int Make(); }
type Plain : Factory {
    int N;
    pub int Make() { return this.N; }
}
type Heap : Factory {
    int N;
    pub int Make() {
        var a = shared Node(this.N, null);
        var b = shared Node(0, null);
        a.Next = b;
        b.Next = a;
        return a.Id;
    }
}
int Run<borrow T>(T obj) where T : Factory { return obj.Make(); }
int Main() { return Run(Heap(42)); }
"#;

#[test]
fn a11_gc_through_constrained_method_rejected_before_backend() {
    let case = Case::new(ANSWER);
    let pure = HEAP.replace("Run(Heap(42))", "Run(Plain(42))");
    let ok = case.file("check", &pure, &["--no-gc"], 0);
    assert_eq!(ok["requires_gc"], false);
    let gc = case.file("check", HEAP, &[], 0);
    assert_eq!(gc["requires_gc"], true);
    let path = array(&gc["gc_path"]);
    assert!(path.len() >= 3, "{gc}");
    assert_eq!(path[0]["site"]["start"], HEAP.find("Run(Heap").unwrap());
    let last = &path.last().unwrap()["site"];
    assert_eq!(last["file"], "main.lite");
    assert_eq!(last["start"], HEAP.find("shared Node").unwrap());
    let check = case.file("check", HEAP, &["--no-gc"], 1);
    let build = case.file("build", HEAP, &["--no-gc"], 1);
    assert_eq!(build["diagnostics"], check["diagnostics"]);
    let d = diagnostic(&check, &["E0501"], last.clone());
    assert_eq!(d["gc_path"], gc["gc_path"]);
    assert!(!case.cwd.join(".lite").exists() && !case.cwd.join("main.exe").exists());
}
