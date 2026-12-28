mod common;
mod semantics;

use common::{Case, example, run};
use serde_json::{Value, json};
use std::fs;
use std::process::Command;

impl Case {
    fn frontend(&self, verb: &str) -> Command {
        let mut command = self.command(verb);
        command.env("LITE_LLC", self.dir.join("missing-llc.exe"));
        command
    }

    fn json(&self, verb: &str, options: &[&str], expected: i32) -> Value {
        let out = run(self.frontend(verb).args(options).arg("--json"), expected);
        let result: Value = serde_json::from_slice(&out.stdout)
            .unwrap_or_else(|e| panic!("expected one JSON document: {e}\n{out:?}"));
        assert_eq!(result["version"], 1);
        assert_eq!(result["ok"], expected == 0);
        let diagnostics = result["diagnostics"].as_array().unwrap();
        assert_eq!(diagnostics.is_empty(), expected == 0, "{result}");
        for d in diagnostics {
            assert_eq!(d["severity"], "error");
            assert!(d["code"].as_str().unwrap().starts_with('E'));
            assert!(!d["message"].as_str().unwrap().is_empty());
            assert!(d["related"].is_array() && d["suggestions"].is_array());
        }
        result
    }

    fn assert_no_build(&self) {
        assert!(!self.dir.join(format!("{}.exe", self.name)).exists());
        let artifacts = self.dir.join(".lite").join(&self.name);
        for ext in ["ll", "obj", "map"] {
            assert!(!artifacts.join(format!("program.{ext}")).exists());
        }
    }
}

fn named<'a>(items: &'a Value, name: &str) -> &'a Value {
    items
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["name"] == name)
        .unwrap_or_else(|| panic!("missing {name} in {items}"))
}

fn span_text<'a>(source: &'a str, span: &Value) -> &'a str {
    let start = span["start"].as_u64().unwrap() as usize;
    let end = span["end"].as_u64().unwrap() as usize;
    &source[start..end]
}

#[test]
fn add_checks_without_llvm_and_build_distinguishes_tool_errors() {
    let source = example("add");
    let valid = Case::new("add", &source);
    run(&mut valid.frontend("check"), 0);
    valid.json("check", &["--no-gc"], 0);
    valid.assert_no_build();
    let tool_error = valid.json("build", &[], 2);
    assert!(tool_error["diagnostics"][0]["primary"].is_null());
    assert!(!valid.dir.join("add.exe").exists());

    let source = source.replace("Add(40, 2)", "Add(40)");
    let invalid = Case::new("add", &source);
    let check = invalid.json("check", &[], 1);
    let build = invalid.json("build", &[], 1);
    assert_eq!(check["diagnostics"], build["diagnostics"]);
    let primary = &check["diagnostics"][0]["primary"];
    assert_eq!(primary["file"], "add.lite");
    assert_eq!(span_text(&source, primary), "Add(40)");
    invalid.assert_no_build();
}

#[test]
fn malformed_utf8_identifies_the_original_bytes_across_commands() {
    let prefix = "// 中文\r\nint Main() { return ";
    let mut bytes = prefix.as_bytes().to_vec();
    bytes.extend_from_slice(b"\xff; }");
    let case = Case::new("encoding", "");
    fs::write(case.dir.join("encoding.lite"), bytes).unwrap();
    let check = case.json("check", &[], 1);
    assert_eq!(
        check["diagnostics"][0]["primary"],
        json!({
            "file":"encoding.lite", "start":prefix.len(), "end":prefix.len()+1
        })
    );
    for command in ["api", "build"] {
        assert_eq!(
            case.json(command, &[], 1)["diagnostics"],
            check["diagnostics"]
        );
    }
    case.assert_no_build();
}

#[test]
fn invocation_errors_are_distinct_from_source_errors() {
    let case = Case::new("valid", "int Main() { return 0; }");
    run(&mut case.frontend("unknown"), 2);
    run(case.frontend("check").arg("--unknown"), 2);
    run(&mut Command::new(env!("CARGO_BIN_EXE_lite")), 2);
    case.assert_no_build();
}

#[test]
fn readonly_error_identifies_the_same_call_and_declaration_in_text_and_json() {
    let lf = example("player").replace("var player", "let player");
    assert_eq!(&lf[325..331], "player");
    assert_eq!(&lf[401..407], "player");
    for source in [
        lf.clone(),
        lf.replace('\n', "\r\n"),
        lf.replace("Hit(mut player)", "print(\"中文👩‍💻\"); Hit(mut player)"),
    ] {
        let case = Case::new("player", &source);
        let result = case.json("check", &[], 1);
        assert_eq!(result["truncated"], false);
        assert_eq!(result["diagnostics"].as_array().unwrap().len(), 1);
        let d = &result["diagnostics"][0];
        assert_eq!(d["code"], "E0201", "{result}");
        assert_eq!(d["phase"], "ownership");
        for fix in d["fixes"].as_array().unwrap() {
            assert_ne!(fix["applicability"], "automatic", "{fix}");
        }
        let use_at = source.find("mut player").unwrap() + "mut ".len();
        let binding = source.find("let player").unwrap() + "let ".len();
        assert_eq!(
            d["primary"],
            json!({"file":"player.lite","start":use_at,"end":use_at+6})
        );
        assert_eq!(
            d["related"][0],
            json!({
                "file":"player.lite","start":binding,"end":binding+6,"reason":"readonly_binding"
            })
        );
        let effects = ["allow_mutation", "copy_value"].map(|action| {
            d["suggestions"]
                .as_array()
                .unwrap()
                .iter()
                .find(|s| s["action"] == action)
                .unwrap()["effect"]
                .as_str()
                .unwrap()
        });
        assert!(effects.iter().all(|e| !e.is_empty()));
        assert_ne!(effects[0], effects[1]);

        let output = run(&mut case.frontend("check"), 1);
        let text = String::from_utf8([output.stdout, output.stderr].concat()).unwrap();
        assert!(
            text.contains("E0201") && text.contains(d["message"].as_str().unwrap()),
            "{text}"
        );
        for offset in [use_at, binding] {
            let line = source[..offset].bytes().filter(|&b| b == b'\n').count() + 1;
            let column = source[..offset]
                .rsplit('\n')
                .next()
                .unwrap()
                .chars()
                .count()
                + 1;
            assert!(
                text.contains(&format!("player.lite:{line}:{column} ")),
                "{text}"
            );
        }
        assert_eq!(
            fs::read_to_string(case.dir.join("player.lite")).unwrap(),
            source
        );
    }
}

#[test]
fn api_describes_value_fields_receivers_and_all_parameter_modes() {
    let source = example("player");
    let case = Case::new("player", &source);
    let api = case.json("api", &["--no-gc"], 0);
    assert_eq!(api["requires_gc"], false);
    let snapshot = named(&api["types"], "Snapshot");
    assert_eq!(snapshot["mutable"], false);
    assert_eq!(named(&snapshot["fields"], "HP")["mutable"], false);
    let player = named(&api["types"], "Player");
    assert_eq!(player["mutable"], true);
    assert_eq!(player["constructible"], false);
    // The same field names occur earlier in Snapshot. Anchor each definition
    // at Player so an incorrect lookup by name alone cannot pass.
    let owner = source.find("mutable type Player").unwrap();
    let definition = |name: &str| {
        let start = owner + source[owner..].find(name).unwrap();
        json!({"file":"player.lite","start":start,"end":start + name.len()})
    };
    assert_eq!(
        player["fields"],
        json!([
            {"name":"Name","type":"string","mutable":false,"public":false,
             "definition":definition("Name")},
            {"name":"HP","type":"int","mutable":true,"public":false,
             "definition":definition("HP")}
        ])
    );
    let save = named(&player["methods"], "Save");
    assert_eq!(save["receiver"], "read");
    assert_eq!(save["params"], json!([]));
    assert_eq!(save["return_type"], "Snapshot");
    let damage = named(&player["methods"], "Damage");
    assert_eq!(damage["receiver"], "mut");
    assert_eq!(
        damage["params"],
        json!([{"name":"amount","type":"int","mode":"read"}])
    );
    assert_eq!(damage["return_type"], "void");
    let hit = named(&api["functions"], "Hit");
    assert_eq!(
        hit["params"],
        json!([{"name":"target","type":"Player","mode":"mut"}])
    );
    assert_eq!(hit["return_type"], "void");
    assert_eq!(named(&api["functions"], "Main")["return_type"], "int");
    for function in [save, damage, hit] {
        assert_eq!(function["requires_gc"], false);
    }
    case.assert_no_build();

    let builder = Case::new("builder", &example("builder"));
    let api = builder.json("api", &[], 0);
    let finish = named(&api["functions"], "Finish");
    assert_eq!(
        finish["params"],
        json!([{"name":"b","type":"StringBuilder","mode":"move"}])
    );
    assert_eq!(finish["return_type"], "string");
    builder.assert_no_build();
}

#[test]
fn cycle_reports_the_path_before_codegen() {
    let source = example("cycle");
    let case = Case::new("cycle", &source);
    let api = case.json("api", &[], 0);
    assert_eq!(api["requires_gc"], true);
    let status = case.json("check", &[], 0);
    assert_eq!(status["requires_gc"], true);
    assert_eq!(status["gc_path"], api["gc_path"]);
    for (step, expected) in status["gc_path"]
        .as_array()
        .unwrap()
        .iter()
        .zip(["MakeCycle", "shared Node"])
    {
        assert_eq!(step["name"], expected);
        assert!(span_text(&source, &step["site"]).contains(expected));
    }
    assert_eq!(status["gc_path"].as_array().unwrap().len(), 2);
    for name in ["Main", "MakeCycle"] {
        assert_eq!(named(&api["functions"], name)["requires_gc"], true);
    }
    let node = named(&api["types"], "Node");
    assert_eq!(named(&node["fields"], "Next")["type"], "Shared<Node>?");
    let check = case.json("check", &["--no-gc"], 1);
    let build = case.json("build", &["--no-gc"], 1);
    assert_eq!(check["diagnostics"], build["diagnostics"]);
    let d = &check["diagnostics"][0];
    assert_eq!(d["code"], "E0501");
    assert_eq!(d["gc_path"], status["gc_path"]);
    let mut path = d["message"].as_str().unwrap();
    for step in ["Main", "MakeCycle", "shared Node"] {
        path = path
            .split_once(step)
            .unwrap_or_else(|| panic!("missing {step} in {d}"))
            .1;
    }
    assert_eq!(d["primary"]["file"], "cycle.lite");
    assert!(
        span_text(&source, &d["primary"]).contains("shared Node"),
        "{d}"
    );
    case.assert_no_build();
}

#[test]
fn reachability_through_recursion_methods_and_untaken_branches() {
    let dead = r#"
        mutable type Node { int Id; }
        type Factory { int Id; void Create() { let n = shared Node(this.Id); } }
        void A(int x) { if (x > 0) { B(x - 1); } else { let f = Factory(x); f.Create(); } }
        void B(int x) { A(x); }
        int Main() { return 0; }
    "#;
    for reachable in [false, true] {
        let source = if reachable {
            dead.replace("return 0;", "if (false) { B(1); } return 0;")
        } else {
            dead.to_owned()
        };
        let case = Case::new("graph", &source);
        let api = case.json("api", &[], 0);
        assert_eq!(api["requires_gc"], reachable);
        assert_eq!(named(&api["functions"], "Main")["requires_gc"], reachable);
        for name in ["A", "B"] {
            assert_eq!(named(&api["functions"], name)["requires_gc"], true);
        }
        let factory = named(&api["types"], "Factory");
        assert_eq!(named(&factory["methods"], "Create")["requires_gc"], true);
        if reachable {
            let result = case.json("build", &["--no-gc"], 1);
            let d = &result["diagnostics"][0];
            assert_eq!(d["code"], "E0501");
            assert!(d["message"].as_str().unwrap().contains("Create"), "{d}");
        } else {
            case.json("check", &["--no-gc"], 0);
        }
        case.assert_no_build();
    }
    let invalid = Case::new("dead", &dead.replace("Node(this.Id)", "Node(true)"));
    invalid.json("check", &["--no-gc"], 1);
}
