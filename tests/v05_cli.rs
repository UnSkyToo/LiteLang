//! Public protocol checks, using separate processes so that all continuation
//! tokens and diagnostic references must be reproducible from disk.
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::atomic::{AtomicUsize, Ordering},
};

struct Case(PathBuf);

impl Case {
    fn new(source: &str) -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("target/v05/cli");
        fs::create_dir_all(&root).unwrap();
        loop {
            let dir = root.join(format!(
                "{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            match fs::create_dir(&dir) {
                Ok(()) => {
                    fs::write(dir.join("main.lite"), source).unwrap();
                    return Self(dir);
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => panic!("{e}"),
            }
        }
    }

    fn run(&self, args: &[&str], exit: i32) -> Vec<u8> {
        let output = Command::new(env!("CARGO_BIN_EXE_lite"))
            .current_dir(&self.0)
            .args(args)
            .output()
            .unwrap();
        assert_eq!(
            output.status.code(),
            Some(exit),
            "{args:?}\n{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(
            output.stderr.is_empty(),
            "{args:?} {}",
            String::from_utf8_lossy(&output.stderr)
        );
        output.stdout
    }

    fn json(&self, args: &[&str], exit: i32) -> Value {
        let bytes = self.run(&[args, &["--json"]].concat(), exit);
        let out: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(bytes, format!("{out}\n").as_bytes());
        if exit != 2
            && let Some(i) = args.iter().position(|&s| s == "--max-bytes")
        {
            assert!(
                bytes.len() <= args[i + 1].parse::<usize>().unwrap(),
                "{args:?}"
            );
        }
        out
    }

    fn v2(&self, args: &[&str], exit: i32) -> Value {
        let v = self.json(&[args, &["--json-version", "2"]].concat(), exit);
        assert_eq!(v["version"], 2);
        assert_eq!(v["command"], args[0]);
        assert_eq!(v["ok"], exit == 0);
        v
    }
}

impl Drop for Case {
    fn drop(&mut self) {
        if !std::thread::panicking() {
            fs::remove_dir_all(&self.0).unwrap();
        } else {
            eprintln!("retaining {}", self.0.display());
        }
    }
}

#[test]
fn new_queries_default_to_v2_and_select_exact_raw_bytes() {
    let src = "// 中\r\nint Main() { return 40 + 2; }\r\n";
    let case = Case::new(src);
    let n = src.find("40").unwrap();
    let span = format!("{n}..{}", n + 6);
    let out = case.json(&["type", "main.lite", "--span", &span, "--why"], 0);
    assert_eq!(out["version"], 2);
    assert_eq!(out["result"]["actual"]["type"], "int");
    assert_eq!(out["result"]["selected"]["start"], n);
    assert_eq!(out["result"]["selected"]["end"], n + 6);
    assert_eq!(out["resolution"], "resolved");
    let text =
        String::from_utf8(case.run(&["type", "main.lite", "--span", &span, "--why"], 0)).unwrap();
    assert!(
        text.contains("operator_result") && text.contains(&format!("main.lite [{n},{})", n + 6))
    );
    let missing = case.json(&["type", "main.lite", "--offset", "2"], 1);
    assert_eq!(missing["resolution"], "missing");
    assert_eq!(missing["coverage"]["complete"], true);
    for args in [
        &["type", "main.lite", "--offset", "4"][..],
        &["type", "main.lite", "--span", "4..6"],
        &["type", "main.lite", "--span", "7..7"],
        &["type", "main.lite", "--span", &span, "--offset", "7"],
        &["ownership", "main.lite", "--offset", "7", "--why"],
        &["type", "main.lite", "--offset", "7", "--json-version", "1"],
        &["context", "main.lite", "--intent", "fix", "--offset", "7"],
        &["explain", "E1002", "--no-gc"],
        &["explain", "E9999"],
        &["check", "main.lite", "--json-version", "3"],
    ] {
        let failed = case.json(args, 2);
        assert_eq!(failed["diagnostics"][0]["code"], "E9001", "{args:?}");
    }
}

const PICK: &str = "T Pick<T>(T a, T b) { return a; }\n\nint Other() { return 4200; }\n\nint Main() {\n    let value = Pick(b'A', 66);\n    return value;\n}\n";

#[test]
fn rules_are_offline_and_instances_are_snapshot_bound() {
    let case = Case::new(PICK);
    let general = case.json(&["explain", "E1002"], 0);
    assert!(general.get("snapshot").is_none() && general.get("coverage").is_none());
    assert_eq!(general["result"]["code"], "E1002");
    assert!(
        general["result"]["examples"]["invalid"]
            .as_str()
            .unwrap()
            .contains("Pick(")
    );
    let check = case.v2(&["check", "main.lite"], 1);
    let d = &check["diagnostics"][0];
    assert_eq!(d["code"], "E1002");
    let reference = d["diagnostic_ref"].as_str().unwrap();
    let explain = ["explain", "main.lite", "--diagnostic", reference];
    let query = case.json(&explain, 1);
    assert_eq!(query["snapshot"], check["snapshot"]);
    assert_eq!(query["result"]["diagnostic"]["diagnostic_ref"], reference);
    let ctx = case.json(
        &[
            "context",
            "main.lite",
            "--intent",
            "fix",
            "--diagnostic",
            reference,
            "--max-bytes",
            "8192",
        ],
        1,
    );
    assert_eq!(ctx["version"], 2);
    assert_eq!(ctx["result"]["intent"], "fix");
    case.json(&[&explain[..], &["--no-gc"]].concat(), 2);
    case.json(&[&explain[..], &["--offset", "94"]].concat(), 2);
    fs::write(case.0.join("main.lite"), PICK.replace("4200", "true")).unwrap();
    let stale = case.json(&explain, 2);
    assert_eq!(stale["diagnostics"][0]["reason"], "stale_reference");
    let fresh = case.v2(&["check", "main.lite"], 1);
    assert_eq!(fresh["diagnostics"][1]["code"], "E1002");
    assert_ne!(fresh["diagnostics"][1]["diagnostic_ref"], reference);
    let focused = case.json(&["type", "main.lite", "--span", "94..108", "--why"], 1);
    assert_eq!(focused["result"]["diagnostic"]["code"], "E1002");
}

#[test]
fn loop_move_explains_both_visits_to_the_same_byte() {
    let src = "void Take(move ListBuilder<int> b, int n) {\n    print($\"{n}\");\n}\n\nint Main() {\n    var b = ListBuilder<int>();\n    foreach (let n in [20, 22]) {\n        Take(move b, n);\n    }\n    return 42;\n}\n";
    assert_eq!(&src[163..164], "b");
    let case = Case::new(src);
    let out = case.json(&["ownership", "main.lite", "--offset", "163"], 1);
    assert_eq!(out["version"], 2);
    assert_eq!(out["result"]["ownership"]["code"], "E0205");
    let evidence = out["result"]["evidence"].as_array().unwrap();
    let steps = evidence
        .iter()
        .filter(|step| {
            matches!(
                step["rule"].as_str(),
                Some("previous_iteration_move" | "loop_back_edge" | "current_iteration_use")
            )
        })
        .collect::<Vec<_>>();
    assert_eq!(steps.len(), 3, "{out}");
    assert_eq!(steps[0]["rule"], "previous_iteration_move");
    assert_eq!(steps[1]["rule"], "loop_back_edge");
    assert_eq!(steps[2]["rule"], "current_iteration_use");
    assert_eq!(steps[0]["site"]["start"], 163);
    assert_eq!(steps[2]["site"], steps[0]["site"]);
}

#[test]
fn impact_keeps_baseline_diagnostics_and_candidate_separate() {
    let case = Case::new(PICK);
    let check = case.v2(&["check", "main.lite"], 1);
    let change = json!({"version":1,"base_snapshot":check["snapshot"],"files":[{
        "file":"main.lite","original_fingerprint":check["inputs"][0]["fingerprint"],
        "edits":[{"start":98,"end":98,"replacement":"<int>","group":"example"}]
    }]});
    fs::write(case.0.join("change.json"), change.to_string()).unwrap();
    let impact = case.v2(&["impact", "main.lite", "--patch", "change.json"], 1);
    assert_eq!(impact["diagnostics"], check["diagnostics"]);
    assert_eq!(impact["result"]["before_ok"], false);
    assert_eq!(impact["result"]["after_ok"], true);
    assert_eq!(impact["result"]["after_diagnostics"], json!([]));
    assert_eq!(impact["result"]["behavior_verified"], false);
    assert_eq!(fs::read_to_string(case.0.join("main.lite")).unwrap(), PICK);
}

#[test]
fn paged_rename_never_exports_a_partial_patch_or_an_apply_token() {
    let mut source = String::from("int Main(){ let item = 42;\n");
    for i in 0..40 {
        source.push_str(&format!("let v{i} = item;\n"));
    }
    source.push_str("return item; }\n");
    let case = Case::new(&source);
    let args = [
        "rename",
        "main.lite",
        "--offset",
        "16",
        "--to",
        "value",
        "--max-bytes",
        "2048",
    ];
    let mut cursor = None::<String>;
    let mut hits = Vec::new();
    loop {
        let mut request = args.to_vec();
        if let Some(ref token) = cursor {
            request.extend(["--cursor", token]);
        }
        let out = case.v2(&request, 0);
        assert!(out["result"]["changeset"].is_null());
        assert!(out["result"]["plan_id"].is_null());
        hits.extend(
            out["result"]["edits"]
                .as_array()
                .unwrap()
                .iter()
                .map(|edit| edit["start"].as_u64().unwrap() as usize),
        );
        cursor = out["page"]["next_cursor"].as_str().map(str::to_owned);
        if cursor.is_none() {
            break;
        }
    }
    assert_eq!(
        hits,
        source
            .match_indices("item")
            .map(|(i, _)| i)
            .collect::<Vec<_>>()
    );
    assert_eq!(
        fs::read_to_string(case.0.join("main.lite")).unwrap(),
        source
    );
}

#[test]
fn diagnostics_and_coverage_continue_without_gaps_or_repetition() {
    let mut source = String::from("int Main(){ return 42; }\n");
    for n in 0..48 {
        source.push_str(&format!("int Bad{n}() {{ return true; }} // 中\n"));
    }
    let case = Case::new(&source);
    let full = case.v2(&["check", "main.lite"], 1);
    assert_eq!(full["diagnostics"].as_array().unwrap().len(), 48);
    let mut got = vec![];
    let mut blocked = vec![];
    let mut cursor = None::<String>;
    let mut at = 0;
    let request = ["check", "main.lite", "--max-bytes", "4096"];
    let first = case.v2(&request, 1);
    loop {
        let mut args = request.to_vec();
        if let Some(ref token) = cursor {
            args.extend(["--cursor", token]);
        }
        let out = case.v2(&args, 1);
        let page = &out["page"];
        assert_eq!(page["start"], at);
        assert_eq!(out["coverage"]["complete"], false);
        assert_eq!(
            out["coverage"]["blocked_total"],
            full["coverage"]["blocked_total"]
        );
        let visible = out["coverage"]["blocked"].as_array().unwrap().len();
        for counts in [
            &out["coverage"]["blocked_by_reason"]["E0104"],
            &out["coverage"]["blocked_by_target"]["main.lite"],
        ] {
            assert_eq!(counts["total"], 48);
            assert_eq!(counts["returned"], visible);
            assert_eq!(counts["omitted"], 48 - visible);
        }
        assert_eq!(out["snapshot"], full["snapshot"]);
        let count = page["returned"].as_u64().unwrap();
        assert!(count > 0);
        at += count;
        got.extend_from_slice(out["diagnostics"].as_array().unwrap());
        blocked.extend_from_slice(out["coverage"]["blocked"].as_array().unwrap());
        cursor = page["next_cursor"].as_str().map(str::to_owned);
        assert_eq!(page["truncated"], cursor.is_some());
        if cursor.is_none() {
            assert_eq!(page["total"], at);
            break;
        }
    }
    assert_eq!(Value::Array(got), full["diagnostics"]);
    assert_eq!(Value::Array(blocked), full["coverage"]["blocked"]);
    let token = first["page"]["next_cursor"].as_str().unwrap();
    for alternative in ["4095", "8192"] {
        case.v2(
            &[
                "check",
                "main.lite",
                "--max-bytes",
                alternative,
                "--cursor",
                token,
            ],
            2,
        );
    }
    case.v2(
        &[
            "check",
            "main.lite",
            "--max-bytes",
            "4096",
            "--cursor",
            "0.invalid",
        ],
        2,
    );
    let tiny = case.v2(&["check", "main.lite", "--max-bytes", "1"], 2);
    assert!(tiny["page"]["next_cursor"].is_null());
    let min = tiny["required_bytes"].as_u64().unwrap();
    assert!(min > 1);
    case.v2(
        &["check", "main.lite", "--max-bytes", &(min - 1).to_string()],
        2,
    );
    case.v2(&["check", "main.lite", "--max-bytes", &min.to_string()], 1);
    fs::write(case.0.join("main.lite"), source.replace("42", "43")).unwrap();
    case.v2(
        &[
            "check",
            "main.lite",
            "--max-bytes",
            "4096",
            "--cursor",
            token,
        ],
        2,
    );
}

#[test]
fn project_api_can_page_inside_one_large_module() {
    let case = Case::new("");
    let root = case.0.join("src/example");
    fs::create_dir_all(&root).unwrap();
    fs::write(
        case.0.join("lite.toml"),
        "[project]\nname = \"demo\"\nsource = \"src\"\n[targets]\napp = \"example\"\n",
    )
    .unwrap();
    let mut src = String::from("int Main(){ return 42; }\n");
    for i in 0..30 {
        src.push_str(&format!("pub int F{i}(){{ return {i}; }}\n"));
    }
    fs::write(root.join("main.lite"), src).unwrap();
    let args = ["api", "--project", "lite.toml", "--target", "app"];
    let all = case.v2(&args, 0);
    let functions = &all["result"]["modules"][0]["functions"];
    assert_eq!(functions.as_array().unwrap().len(), 30);
    let mut seen = vec![];
    let mut cursor = None::<String>;
    let path = "/result/modules/0/functions";
    loop {
        let mut request = args.to_vec();
        request.extend(["--max-bytes", "4096"]);
        if let Some(ref token) = cursor {
            request.extend(["--cursor", token]);
        }
        let out = case.v2(&request, 0);
        if cursor.is_none() {
            assert_eq!(
                out.pointer(path).unwrap(),
                &json!({"detail_path":path,"total":30})
            );
        }
        for row in out["details"].as_array().unwrap() {
            assert_eq!(row["path"], path);
            assert_eq!(row["index"], seen.len());
            seen.push(row["item"].clone());
        }
        cursor = out["page"]["next_cursor"].as_str().map(str::to_owned);
        if cursor.is_none() {
            break;
        }
    }
    assert_eq!(Value::Array(seen), *functions);
}

#[test]
fn old_commands_keep_file_semantics_and_protect_writes() {
    let src = "int Answer(){ return 42; }\nint Main(){ return Answer(); }\n";
    let case = Case::new(src);
    for kind in ["check", "api", "fix"] {
        let args = [kind, "main.lite"];
        let v1 = case.json(&args, 0);
        assert_eq!(v1["version"], 1);
        assert_eq!(
            case.json(&[kind, "main.lite", "--json-version", "1"], 0),
            v1
        );
        let v2 = case.v2(&args, 0);
        assert_eq!(v2["coverage"]["scope"], "entry");
        if kind == "api" {
            assert_eq!(v2["result"]["functions"], v1["functions"]);
        }
    }
    let api = case.v2(&["api", "std.io"], 0);
    assert_eq!(api["result"]["module"], "std.io");
    for kind in [
        "symbols",
        "deps",
        "definition",
        "resolve",
        "references",
        "context",
        "impact",
    ] {
        let args = [kind, "main.lite", "--offset", "4"];
        let v = case.v2(&args, 0);
        assert_eq!(v["resolution"], "resolved");
        assert_eq!(v["result"]["symbol"]["name"], "Answer");
    }
    let rename = ["rename", "main.lite", "--offset", "4", "--to", "Value"];
    let v1 = case.json(&rename, 0);
    let v2 = case.v2(&rename, 0);
    assert_ne!(v1["plan_id"], v2["result"]["plan_id"]);
    let id = v2["result"]["plan_id"].as_str().unwrap();
    case.v2(
        &[
            &rename[..],
            &["--apply", "--plan-id", id, "--max-bytes", "1"],
        ]
        .concat(),
        2,
    );
    case.v2(
        &[
            &rename[..],
            &["--apply", "--plan-id", v1["plan_id"].as_str().unwrap()],
        ]
        .concat(),
        2,
    );
    assert_eq!(fs::read_to_string(case.0.join("main.lite")).unwrap(), src);
    let modified = src.replace("42", "43");
    fs::write(case.0.join("main.lite"), &modified).unwrap();
    case.v2(&[&rename[..], &["--apply", "--plan-id", id]].concat(), 2);
    assert_eq!(
        fs::read_to_string(case.0.join("main.lite")).unwrap(),
        modified
    );
    case.v2(&["build", "main.lite", "--max-bytes", "1"], 2);
    assert!(!case.0.join(".lite").exists() && !case.0.join("main.exe").exists());
    let bad = "int Main(){ return 42 }\n";
    fs::write(case.0.join("main.lite"), bad).unwrap();
    case.v2(&["fix", "main.lite", "--apply", "--max-bytes", "1"], 2);
    assert_eq!(fs::read_to_string(case.0.join("main.lite")).unwrap(), bad);
    let fixed = case.v2(&["fix", "main.lite", "--apply"], 0);
    assert_eq!(fixed["result"]["applied"], true);
    assert_eq!(fixed["diagnostics"], json!([]));
    assert_eq!(
        fixed["snapshot"],
        case.v2(&["check", "main.lite"], 0)["snapshot"]
    );
}

fn copy_tree(from: &Path, to: &Path) {
    fs::create_dir(to).unwrap();
    for entry in fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let path = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_tree(&entry.path(), &path);
        } else {
            fs::copy(entry.path(), path).unwrap();
        }
    }
}

#[test]
fn frozen_three_target_add_error_fits_first_page() {
    let case = Case::new("");
    let old = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/v04/selfhost");
    copy_tree(&old, &case.0.join("selfhost"));
    let path = "src/cmd/resolver/main.lite";
    let entry = case.0.join("selfhost").join(path);
    let source = fs::read_to_string(&entry)
        .unwrap()
        .replace("inputs.Add(arg);", "inputs.Add(true);");
    assert_eq!(&source[584..588], "true");
    fs::write(entry, source).unwrap();
    let request = [
        "--project",
        "selfhost/lite.toml",
        "--all-targets",
        "--no-gc",
        "--file",
        path,
    ];
    let out = case.json(
        &[
            &["type"][..],
            &request,
            &["--offset", "584", "--why", "--max-bytes", "4096"],
        ]
        .concat(),
        1,
    );
    assert_eq!(out["coverage"]["scope"], "project");
    assert_eq!(
        out["coverage"]["targets"],
        json!(["lexer", "parser", "resolver"])
    );
    assert_eq!(out["coverage"]["complete"], false);
    assert_eq!(out["result"]["actual"]["type"], "bool");
    assert_eq!(out["result"]["expected"]["type"], "string");
    assert_eq!(
        out["result"]["conversion"]["reason"],
        "no_implicit_conversion"
    );
    assert_eq!(out["diagnostics"][0]["code"], "E0104");
    assert!(
        out["result"]["evidence"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["type"] == "ListBuilder<string>" && e["start"] == 328 && e["end"] == 349),
        "{out}"
    );
    let ctx = case.v2(
        &[
            &["context"][..],
            &request,
            &[
                "--offset",
                "580",
                "--intent",
                "inspect",
                "--max-bytes",
                "16384",
            ],
        ]
        .concat(),
        1,
    );
    assert_eq!(ctx["resolution"], "resolved");
    assert_eq!(ctx["coverage"]["complete"], false);
    eprintln!(
        "A24 type {} bytes, context {} bytes (including LF)",
        out.to_string().len() + 1,
        ctx.to_string().len() + 1
    );
}
