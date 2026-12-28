use super::*;
use std::collections::BTreeSet;

#[test]
fn a16_intents_and_levels_preserve_contract_and_distinguish_direct_evidence() {
    let case = Case::project();
    for (intent, level) in [
        ("inspect", "summary"),
        ("change-signature", "direct"),
        ("rename", "expanded"),
    ] {
        let v = case.all(
            "context",
            &[
                "--symbol",
                "first.Next",
                "--intent",
                intent,
                "--level",
                level,
            ],
            0,
        );
        coverage(&v, "project", &["alpha", "beta"], true);
        assert_eq!(v["resolution"], "resolved");
        location(&v["symbol"]["definition"], FIRST, 8, 4);
        assert_eq!(v["intent"], intent);
        assert_eq!(v["level"], level);
        let contract = &v["contract"];
        assert_eq!(contract["public"], true);
        assert_eq!(contract["params"][0]["name"], "x");
        assert_eq!(contract["params"][0]["type"], "int");
        assert_eq!(contract["params"][0]["mode"], "read");
        assert_eq!(contract["return_type"], "int");
        assert_eq!(contract["requires_gc"], false);
        assert_eq!(contract["effects"], json!([]));
        assert_eq!(v["page"]["truncated"], false);
        let call = ALPHA.find("Next(n)").unwrap();
        assert_eq!(has_location(&v, A, call, 4), level != "summary", "{v}");
        if level != "summary" {
            assert_eq!(array(&v["references"]).len(), 3);
            if level == "expanded" {
                assert!(contains(&v["references"], "math.Next(n)"), "{v}");
                assert!(!array(&v["callers"]).is_empty());
            }
            assert!(
                has_location(&v, A, ALPHA.find("Next(10)").unwrap(), 4),
                "{v}"
            );
            assert!(
                has_location(&v, BRIDGE, RUN.find("Next").unwrap(), 4),
                "{v}"
            );
            assert!(!has_location(&v, B, BETA.rfind("Next").unwrap(), 4));
        }
    }
    let source = navigation::INTERFACE;
    let case = Case::new(MAIN, source);
    let v = case.report(
        &["context", MAIN, "--offset", "10", "--intent", "extend"],
        0,
    );
    assert!(contains(&v, "Read") && contains(&v, "Live"), "{v}");
    assert!(!contains(&v, "Lookalike"), "{v}");
}

#[test]
fn a16_signature_context_distinguishes_error_mapping_and_matching() {
    let src = "enum Fault { Empty }\nenum Outer { Wrapped(Fault) }\n\
        int Read(int n) throws Fault { if (n == 0) { throw Fault.Empty; } return n; }\n\
        int Wrap() throws Outer { return Read(1)?(Outer.Wrapped); }\n\
        int Main() { return match (Read(42)) { Ok(x) => x, Err(_) => 0 }; }";
    let case = Case::new(MAIN, src);
    let v = case.report(
        &[
            "context",
            MAIN,
            "--offset",
            &src.find("Read").unwrap().to_string(),
            "--intent",
            "change-signature",
        ],
        0,
    );
    assert_eq!(v["level"], "direct");
    assert_eq!(v["contract"]["throws"], "Fault");
    let hits = array(&v["references"]);
    assert_eq!(hits.len(), 2);
    for (hit, call) in hits.iter().zip(["Read(1)", "Read(42)"]) {
        let at = src.find(call).unwrap();
        location(hit, MAIN, at, 4);
        location(&hit["call"], MAIN, at, call.len());
        assert_eq!(hit["arguments"][0]["mode"], "read");
    }
    assert_eq!(hits[0]["error_handling"], "map");
    assert_eq!(hits[0]["mapping"]["name"], "Outer.Wrapped");
    assert_eq!(hits[1]["error_handling"], "match");
}

#[test]
fn a16_shared_calls_have_no_duplicate_target_and_no_missing_owner() {
    let case = Case::project();
    let v = case.all("references", &["--symbol", "first.Next"], 0);
    coverage(&v, "project", &["alpha", "beta"], true);
    let mut hits = vec![];
    for hit in array(&v["references"]) {
        assert_eq!(hit["role"], "call");
        let start = hit["start"].as_u64().unwrap() as usize;
        assert_eq!(hit["end"], start + 4);
        for target in array(&hit["targets"]) {
            hits.push((token(&hit["file"]), start, token(target)));
        }
    }
    hits.sort_unstable();
    assert_eq!(
        hits,
        [
            (BRIDGE, RUN.find("Next").unwrap(), "alpha"),
            (BRIDGE, RUN.find("Next").unwrap(), "beta"),
            (A, ALPHA.find("Next(10)").unwrap(), "alpha"),
            (A, ALPHA.find("Next(n)").unwrap(), "alpha"),
        ]
    );
    case.write(B, &BETA.replace("bridge.Run()", "missing"));
    let v = case.report(
        &[
            "context",
            "--project",
            "lite.toml",
            "--target",
            "alpha",
            "--symbol",
            "first.Next",
            "--intent",
            "rename",
        ],
        0,
    );
    coverage(&v, "target", &["alpha"], true);
    let partial = case.all(
        "context",
        &["--symbol", "first.Next", "--intent", "rename"],
        1,
    );
    coverage(&partial, "project", &["alpha", "beta"], false);
    assert_eq!(partial["resolution"], "resolved");
    assert_eq!(partial["page"]["truncated"], false);
    assert!(has_location(&partial, A, ALPHA.find("Next(n)").unwrap(), 4));
    assert!(contains(&partial["diagnostics"], "E0103"));
}

const FILE: &str = "src/cmd/alpha/调用 甲.lite";
const PAGE: &[&str] = &[
    "context",
    "--project",
    "lite.toml",
    "--all-targets",
    "--symbol",
    "first.Next",
    "--intent",
    "rename",
    "--level",
    "direct",
    "--max-bytes",
    "8192",
    "--json",
];

fn many() -> (Case, Vec<usize>) {
    let case = Case::project();
    // Keep a single target with a large, independently numbered list of uses.
    case.write("lite.toml", &MANIFEST.replace("beta = \"cmd.beta\"\n", ""));
    fs::remove_file(case.0.join(A)).unwrap();
    let mut text = String::from("import first;\nint Main() {\n");
    let mut positions = Vec::new();
    for i in 0..180 {
        text.push_str(&format!("    let n{i} = first."));
        positions.push(text.len());
        text.push_str("Next(1); // 测试🦀\n");
    }
    text.push_str("    return 42;\n}\n");
    case.write(FILE, &text);
    (case, positions)
}

fn page(case: &Case, cursor: Option<&str>) -> Value {
    let mut args = PAGE.to_vec();
    if let Some(cursor) = cursor {
        args.extend(["--cursor", cursor]);
    }
    let out = case.offline(&args, &[0]);
    assert!(out.stdout.len() <= 8192, "{} bytes", out.stdout.len());
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["query"], "context");
    assert_eq!(v["version"], 1);
    coverage(&v, "project", &["alpha"], true);
    location(&v["symbol"]["definition"], FIRST, 8, 4);
    v
}

#[test]
fn a16_entire_utf8_pages_make_progress_without_omitted_or_repeated_calls() {
    let (case, expected) = many();
    let mut seen = BTreeSet::new();
    let mut cursor = None;
    let mut snapshot = None;
    let mut actual = vec![];
    loop {
        let v = page(&case, cursor.as_deref());
        let id = token(&v["snapshot"]);
        assert_eq!(snapshot.get_or_insert_with(|| id.to_owned()), id);
        let p = &v["page"];
        assert_eq!(p["total"], expected.len(), "{v}");
        let hits = array(&v["references"]);
        assert_eq!(p["returned"], hits.len());
        assert!(!hits.is_empty(), "{v}");
        for hit in hits {
            let at = expected[actual.len()];
            location(hit, FILE, at, 4);
            actual.push(at);
        }
        assert_eq!(p["truncated"], actual.len() < expected.len());
        if actual.len() == expected.len() {
            assert!(p["next_cursor"].is_null());
            break;
        }
        let next = token(&p["next_cursor"]).to_owned();
        assert!(seen.insert(next.clone()), "repeated cursor");
        cursor = Some(next);
    }
    assert_eq!(actual, expected);
    assert!(!seen.is_empty());
}

#[test]
fn a16_partial_rename_preview_still_authorizes_only_the_complete_checked_plan() {
    let (case, positions) = many();
    let full = case.all("rename", rename::RENAME, 0);
    let args = [
        &["rename", "--project", "lite.toml", "--all-targets"][..],
        rename::RENAME,
        &["--max-bytes", "4096", "--json"],
    ]
    .concat();
    let out = case.offline(&args, &[0]);
    assert!(out.stdout.len() <= 4096);
    let preview: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(preview["page"]["total"], positions.len() + 1);
    assert_eq!(preview["page"]["truncated"], true);
    assert_eq!(preview["plan_id"], full["plan_id"]);
    let id = token(&preview["plan_id"]);
    let original = fs::read_to_string(case.0.join(FILE)).unwrap();
    let apply = [
        rename::RENAME,
        &["--apply", "--allow-public", "--plan-id", id],
    ]
    .concat();
    case.offline(
        &[
            &["rename", "--project", "lite.toml", "--all-targets"][..],
            &apply,
            &["--max-bytes", "1"],
        ]
        .concat(),
        &[2],
    );
    assert_eq!(case.all("rename", &apply, 0)["applied"], true);
    case.expect(FILE, &original.replace("first.Next(1)", "first.Advance(1)"));
    case.expect(FIRST, &OPS.replace("Next", "Advance"));
    case.all("check", &[], 0);
}

#[test]
fn a16_tiny_budget_and_mismatched_or_stale_cursor_fail_cleanly() {
    let (case, _) = many();
    let small = case.offline(
        &[
            "context",
            "--project",
            "lite.toml",
            "--all-targets",
            "--symbol",
            "first.Next",
            "--max-bytes",
            "1",
            "--json",
        ],
        &[2],
    );
    let error: Value = serde_json::from_slice(&small.stdout).unwrap();
    assert!(error["page"]["next_cursor"].is_null());
    let size_in_message = any(&error, |item| {
        item["message"].as_str().is_some_and(|s| {
            s.split(|c: char| !c.is_ascii_digit())
                .any(|number| number.parse::<usize>().is_ok_and(|n| n > 1))
        })
    });
    assert!(
        size_in_message
            || any(&error, |v| v["required_bytes"]
                .as_u64()
                .is_some_and(|n| n > 1)),
        "{error}"
    );

    let first = page(&case, None);
    let cursor = token(&first["page"]["next_cursor"]);
    let continued = [PAGE, &["--cursor", cursor]].concat();
    for (old, new) in [
        ("first.Next", "first.Offset"),
        ("rename", "change-signature"),
        ("direct", "expanded"),
    ] {
        let mut args = continued.clone();
        let index = args.iter().position(|a| *a == old).unwrap();
        args[index] = new;
        case.offline(&args, &[2]);
    }
    case.write(FIRST, &OPS.replace("+ 1", "+ 2"));
    case.offline(&continued, &[2]);
}
