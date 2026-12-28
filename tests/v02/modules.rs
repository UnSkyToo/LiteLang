use super::*;

const MAIN: &str = include_str!("duo/main.lite");
const SCANNER: &str = include_str!("duo/scanner.lite");

pub(super) fn duo() -> Case {
    let case = Case::new("main", MAIN);
    case.module("scanner.lite", SCANNER);
    case
}

#[test]
fn a02_embedded_and_user_apis_work_without_a_backend_or_main() {
    let case = duo();
    assert_eq!(case.check(true, 0)["requires_gc"], false);
    // File and standard-library queries must not implicitly search for projects.
    case.module("lite.toml", "[invalid");
    case.module("other.lite", "int Main() { return 1; }");
    assert_eq!(case.check(true, 0)["requires_gc"], false);
    let scanner = case.frontend("api", "scanner.lite", true, 0);
    assert_eq!(scanner["imports"][0]["module"], "std.ascii");
    assert!(span(SCANNER, "scanner.lite", &scanner["imports"][0]["site"]).contains("std.ascii"));
    let count = named(&scanner["functions"], "CountLeadingDigits");
    assert_eq!(count["module"], "scanner");
    assert_eq!(count["public"], true);
    assert_eq!(
        span(SCANNER, "scanner.lite", &count["definition"]),
        "CountLeadingDigits"
    );
    assert_eq!(
        count["params"],
        json!([{"name":"source","mode":"read","type":"string"}])
    );
    assert_eq!(count["return_type"], "int");
    assert_eq!(count.get("throws"), Some(&Value::Null));
    assert_eq!(count["io"], json!([]));
    assert_eq!(count["effects"], json!([]));
    assert_eq!(count["conditional_effects"], json!([]));
    assert_eq!(count["requires_gc"], false);

    let ascii = case.frontend("api", "std.ascii", true, 0);
    assert_eq!(ascii["functions"].as_array().unwrap().len(), 4);
    for name in ["IsDigit", "IsHexDigit", "IsLetter", "IsWhitespace"] {
        let f = named(&ascii["functions"], name);
        assert_eq!(f["module"], "std.ascii");
        assert_eq!(f["params"][0]["type"], "byte");
        assert_eq!(f["return_type"], "bool");
        assert_eq!(f["io"], json!([]));
        assert_eq!(f["requires_gc"], false);
    }

    let io = case.frontend("api", "std.io", true, 0);
    assert_eq!(io["file"], "std.io");
    assert_eq!(io["stdlib_version"], env!("CARGO_PKG_VERSION"));
    assert_eq!(io["functions"].as_array().unwrap().len(), 5);
    for (name, stream, params) in [
        ("ReadStdinUtf8", "stdin", 0),
        ("Write", "stdout", 1),
        ("WriteLine", "stdout", 1),
        ("FlushStdout", "stdout", 0),
        ("WriteErrorLine", "stderr", 1),
    ] {
        let f = named(&io["functions"], name);
        assert_eq!(f["module"], "std.io");
        assert_eq!(f["params"].as_array().unwrap().len(), params);
        if params == 1 {
            assert_eq!(f["params"][0]["type"], "string");
            assert_eq!(f["params"][0]["mode"], "read");
        }
        let read = stream == "stdin";
        assert_eq!(f["return_type"], if read { "string" } else { "void" });
        assert_eq!(
            f["throws"],
            if read {
                "io.InputError"
            } else {
                "io.OutputError"
            }
        );
        assert_eq!(f["io"], json!([stream]));
        assert!(
            f["effects"]
                .as_array()
                .is_some_and(|items| items.iter().all(Value::is_string)),
            "{f}"
        );
        assert_eq!(f["conditional_effects"], json!([]));
        assert_eq!(f["requires_gc"], false);
    }
    for (name, variants) in [
        ("InputError", &["InvalidUtf8", "IoError", "TooLarge"][..]),
        ("OutputError", &["Stdout", "Stderr"][..]),
    ] {
        let entries = &named(&io["enums"], name)["variants"];
        assert_eq!(entries.as_array().unwrap().len(), variants.len());
        for variant in variants {
            let item = named(entries, variant);
            assert_eq!(item["definition"]["file"], "std.io");
            assert_eq!(
                item["payload"],
                if *variant == "InvalidUtf8" {
                    "io.ByteRange"
                } else {
                    "int"
                }
            );
        }
    }
    let range = named(&io["types"], "ByteRange");
    for name in ["Start", "End"] {
        let endpoint = named(&range["fields"], name);
        assert_eq!(endpoint["type"], "int");
        assert_eq!(endpoint["public"], true);
        assert_eq!(endpoint["definition"]["file"], "std.io");
    }
}

#[test]
fn a02_public_roots_hide_private_helpers_and_union_their_streams() {
    let case = Case::new(
        "logger",
        r#"
        import std.io;
        void Trace(string text) throws io.OutputError {
            print(text);
            io.WriteErrorLine(text)?;
            print(text);
        }
        pub void Log(string text) throws io.OutputError { Trace(text)?; }
    "#,
    );
    let api = case.frontend("api", "logger.lite", true, 0);
    assert_eq!(api["functions"].as_array().unwrap().len(), 1);
    let log = named(&api["functions"], "Log");
    assert_eq!(log["throws"], "io.OutputError");
    let mut streams = log["io"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect::<Vec<_>>();
    streams.sort_unstable();
    assert_eq!(streams, ["stderr", "stdout"]);
    assert_eq!(case.frontend("api", "logger.lite", true, 0), api);
    case.module(
        "logger.lite",
        "pub int Good() { return 0; } int Bad() { return false; }",
    );
    let err = case.frontend("api", "logger.lite", false, 1);
    assert_eq!(err["diagnostics"][0]["primary"]["file"], "logger.lite");
}

pub(super) fn diamond() -> Case {
    let case = Case::new(
        "main",
        r#"
        import left;
        import right;
        int Main() { print(right.Get()); return left.Get(); }
    "#,
    );
    let left = r#"import base; int    Local() { let x = 123; return x + base.One(); } pub int Get() { return Local(); }"#;
    let right = r#"import base; string Local() { let x = "Z"; return x + base.Text(); } pub string Get() { return Local(); }"#;
    assert_eq!(left.find("123").unwrap(), right.find("\"Z\"").unwrap());
    case.module("left.lite", left);
    case.module("right.lite", right);
    case.module(
        "base.lite",
        r#"pub int One() { return 1; } pub string Text() { return "!"; }"#,
    );
    case
}

#[test]
fn a02_same_offsets_and_names_keep_their_module_identity() {
    diamond().check(true, 0);
    let case = duo();
    let private = SCANNER.replace("pub int", "int");
    case.module("scanner.lite", &private);
    let check = case.check(true, 1);
    let d = diagnostic(&check, "E0604");
    assert!(
        span(MAIN, "main.lite", &d["primary"]).contains("CountLeadingDigits"),
        "{d}"
    );
    related(d, "scanner.lite", &private, "CountLeadingDigits");
    assert_eq!(
        check["diagnostics"],
        case.frontend("build", "main.lite", true, 1)["diagnostics"]
    );
    let out = run(&mut case.command("check"), 1);
    let text = String::from_utf8([out.stdout, out.stderr].concat()).unwrap();
    for part in ["E0604", "main.lite:5:", "scanner.lite:3:"] {
        assert!(text.contains(part), "{text}");
    }
}

#[test]
fn a02_public_signatures_cannot_expose_private_types() {
    for signature in [
        "pub void Pass(Hidden h) {}",
        "pub Hidden Make() { return Hidden(1); }",
        "pub type Outer { pub Hidden Value; }",
        "pub enum Outer { Bad(Hidden) }",
        "pub void Work() throws Hidden { throw Hidden(1); }",
        "pub type Outer { int X; pub void Pass(Hidden h) {} }",
    ] {
        let case = Case::new("main", "import api; int Main() { return 0; }");
        let source = format!("type Hidden {{ int X; }}\n{signature}");
        case.module("api.lite", &source);
        let d = case.error("E0604");
        assert_eq!(d["primary"]["file"], "api.lite", "{signature}\n{d}");
        assert!(
            d["primary"]["start"].as_u64().unwrap() >= source.find('\n').unwrap() as u64,
            "{d}"
        );
        related(&d, "api.lite", &source, "Hidden");
    }
}

#[test]
fn private_members_can_use_hidden_types_without_exporting_them() {
    let main = "import api; int Main() { let v = api.Make(); return v.Read(); }";
    let case = Case::new("main", main);
    let source = r#"
        type Hidden { int X; }
        pub type Outer {
            Hidden Value;
            int Pass(Hidden h) { return h.X; }
            int Unwrap() { return this.Pass(this.Value); }
            pub int Read() { return this.Unwrap(); }
        }
        pub Outer Make() { return Outer(Hidden(42)); }
    "#;
    case.module("api.lite", source);
    case.check(true, 0);
    let api = case.frontend("api", "api.lite", true, 0);
    assert_eq!(api["types"].as_array().unwrap().len(), 1);
    let outer = named(&api["types"], "Outer");
    assert_eq!(outer["constructible"], false);
    assert_eq!(outer["fields"], json!([]));
    assert_eq!(outer["methods"].as_array().unwrap().len(), 1);
    assert_eq!(named(&outer["methods"], "Read")["public"], true);
    for (access, member) in [("v.Value.X", "Value"), ("v.Unwrap()", "Unwrap")] {
        let caller = main.replace("v.Read()", access);
        case.module("main.lite", &caller);
        let d = case.error("E0604");
        assert!(
            span(&caller, "main.lite", &d["primary"]).contains(member),
            "{d}"
        );
        related(&d, "api.lite", source, member);
    }
}

#[test]
fn a02_resolution_is_file_local_case_sensitive_and_cycle_aware() {
    let case = Case::new("main", "import scanner; int Main() { return 0; }");
    assert_eq!(case.error("E0601")["primary"]["file"], "main.lite");
    case.module("Scanner.lite", SCANNER);
    assert_eq!(case.error("E0601")["primary"]["file"], "main.lite");
    for imports in [
        "import scanner; import scanner;",
        "import ascii; import std.ascii;",
    ] {
        let case = Case::new("main", &format!("{imports} int Main() {{ return 0; }}"));
        case.module("scanner.lite", SCANNER);
        case.module("ascii.lite", "pub int One() { return 1; }");
        let d = case.error("E0602");
        assert_eq!(d["primary"]["file"], "main.lite");
        assert!(!d["related"].as_array().unwrap().is_empty(), "{d}");
    }
    let main = "import scanner; int Main() { let ok = ascii.IsDigit(b'0'); return 0; }";
    let case = Case::new("main", main);
    case.module("scanner.lite", SCANNER);
    let result = case.check(false, 1);
    assert!(
        span(main, "main.lite", &result["diagnostics"][0]["primary"]).contains("ascii"),
        "{result}"
    );

    let case = Case::new("main", "import alpha; int Main() { return 0; }");
    let cycle = [
        ("alpha.lite", "import beta;"),
        ("beta.lite", "import gamma;"),
        ("gamma.lite", "import alpha;"),
    ];
    for (file, src) in cycle {
        case.module(file, src);
    }
    let d = case.error("E0603");
    let mut path = d["message"].as_str().unwrap();
    for name in ["alpha", "beta", "gamma", "alpha"] {
        path = path
            .split_once(name)
            .unwrap_or_else(|| panic!("incomplete path in {d}"))
            .1;
    }
    for (file, source) in cycle {
        assert!(
            std::iter::once(&d["primary"])
                .chain(d["related"].as_array().unwrap())
                .any(|s| s["file"] == file && !span(source, file, s).is_empty()),
            "{d}"
        );
    }
}

#[test]
fn a02_permissions_and_diagnostics_use_original_byte_positions() {
    let model = "pub mutable type Box { pub mut int Value; pub constructor; }\r\npub void Put(mut Box b) { b.Value = 1; }";
    let main = "\u{feff}import model;\r\nint Main() { let item = model.Box(0); // 💡\r\n    model.Put(mut item); return item.Value; }";
    let case = Case::new("main", main);
    case.module("model.lite", model);
    let d = case.error("E0201");
    assert_eq!(span(main, "main.lite", &d["primary"]), "item");
    assert_eq!(d["primary"]["start"], main.rfind("item);").unwrap());
    related(&d, "main.lite", main, "item");
    case.module("main.lite", &main.replace("let item", "var item"));
    case.check(true, 0);
    let api = case.frontend("api", "model.lite", true, 0);
    let record = named(&api["types"], "Box");
    assert_eq!(record["constructible"], true);
    assert_eq!(named(&record["fields"], "Value")["mutable"], true);
    let prefix = "\u{feff}// 中文\r\npub int Value() { return ";
    let mut bytes = prefix.as_bytes().to_vec();
    bytes.extend_from_slice(&[0xe4, 0xb8]);
    fs::write(case.dir.join("model.lite"), bytes).unwrap();
    let d = case.error("E0000");
    assert_eq!(
        d["primary"],
        json!({"file":"model.lite","start":prefix.len(),"end":prefix.len()+2})
    );
}

const HEAP: &str = include_str!("heap.lite");
const BRIDGE: &str = "import heap; pub void Run() { heap.Allocate(); }";
const REACHABLE: &str = "import bridge; int Main() { bridge.Run(); return 0; }";
pub(super) const UNREACHABLE: &str = "import bridge; int Main() { return 0; }";

pub(super) fn gc_case() -> Case {
    let case = Case::new("main", REACHABLE);
    case.module("bridge.lite", BRIDGE);
    case.module("heap.lite", HEAP);
    case
}

#[test]
fn a10_gc_paths_cross_files_and_follow_the_requested_roots() {
    let case = gc_case();
    let ok = case.check(false, 0);
    assert_eq!(ok["requires_gc"], true);
    let path = ok["gc_path"].as_array().unwrap();
    assert_eq!(path.len(), 3);
    for (step, (file, source, name)) in path.iter().zip([
        ("main.lite", REACHABLE, "Run"),
        ("bridge.lite", BRIDGE, "Allocate"),
        ("heap.lite", HEAP, "shared Node"),
    ]) {
        assert!(span(source, file, &step["site"]).contains(name), "{step}");
    }
    let strict = case.check(true, 1);
    let d = diagnostic(&strict, "E0501");
    assert_eq!(d["gc_path"], ok["gc_path"]);
    assert_eq!(d["primary"], path[2]["site"]);
    assert_eq!(
        case.frontend("build", "main.lite", true, 1)["diagnostics"],
        strict["diagnostics"]
    );
    case.module("main.lite", UNREACHABLE);
    assert_eq!(case.check(true, 0)["requires_gc"], false);
    let api = case.frontend("api", "bridge.lite", false, 0);
    let run = named(&api["functions"], "Run");
    assert_eq!(run["requires_gc"], true);
    assert_eq!(run["io"], json!(["stdout"]));
    diagnostic(&case.frontend("api", "bridge.lite", true, 1), "E0501");
    case.module(
        "bridge.lite",
        "import heap; pub type Worker { int Id; pub void Run() { heap.Allocate(); } }",
    );
    let api = case.frontend("api", "bridge.lite", false, 0);
    let worker = named(&api["types"], "Worker");
    let method = named(&worker["methods"], "Run");
    assert_eq!(method["requires_gc"], true);
    assert_eq!(method["io"], json!(["stdout"]));
    diagnostic(&case.frontend("api", "bridge.lite", true, 1), "E0501");
    // The same method is not a library root when private, but its effects
    // must still reach a public method that calls it.
    for (body, reachable) in [("", false), ("this.Run();", true)] {
        case.module(
            "bridge.lite",
            &format!(
                "import heap; pub type Worker {{ int Id; void Run() {{ heap.Allocate(); }} pub void Start() {{ {body} }} }}"
            ),
        );
        let api = case.frontend("api", "bridge.lite", !reachable, 0);
        let worker = named(&api["types"], "Worker");
        assert_eq!(worker["fields"], json!([]));
        assert_eq!(worker["methods"].as_array().unwrap().len(), 1);
        let start = named(&worker["methods"], "Start");
        let streams = if reachable {
            json!(["stdout"])
        } else {
            json!([])
        };
        for item in [&api, start] {
            assert_eq!(item["requires_gc"], reachable);
            assert_eq!(item["io"], streams);
        }
        if reachable {
            diagnostic(&case.frontend("api", "bridge.lite", true, 1), "E0501");
        }
    }
    case.module(
        "bridge.lite",
        "import heap; void Dead() { heap.Allocate(); } pub void Live() {}",
    );
    assert_eq!(
        case.frontend("api", "bridge.lite", true, 0)["requires_gc"],
        false
    );
}
