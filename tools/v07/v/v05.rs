// Private symbol resolution cross-checks declaration, instance and LLVM body.
fn v_function<'a>(run: &'a Run, declaration: &str, result: &str) -> &'a str {
    let mut rows = run.report["instances"].as_array().unwrap().iter()
        .filter(|row| row["declaration"] == declaration);
    let symbol = rows.next().unwrap()["symbol"].as_str().unwrap();
    assert!(rows.next().is_none(), "ambiguous {declaration}");
    let signature = format!("define internal {result} @{symbol}(");
    assert_eq!(run.ir.matches(&signature).count(), 1);
    run.ir.split_once(&signature).unwrap().1.split_once("\n}").unwrap().0
}

fn v_indirect_handoff(run: &Run) {
    use std::collections::HashMap;
    let body = v_function(run, "Run", "i32");
    let step = v_function(run, "Step", "i32");
    assert!(step.contains("ret i32 0") && step.contains("ret i32 1"));
    let step_name = run.report["instances"].as_array().unwrap().iter()
        .find(|v| v["declaration"] == "Step").unwrap()["symbol"].as_str().unwrap();
    let blocks: HashMap<_,_> = body.split('\n').filter_map(|line| line.strip_suffix(':'))
        .map(|label| (label, body.split_once(&format!("\n{label}:\n")).unwrap().1
              .lines().take_while(|s| s.starts_with("  ")).map(str::trim).collect::<Vec<_>>())).collect();
    let direct = format!("call i32 @{step_name}(");
    let calls = |needle: &str| {
        let mut found = blocks.values().filter(|lines| lines.iter().any(|s| s.contains(needle)));
        let lines = found.next().unwrap();
        assert!(found.next().is_none(), "ambiguous call");
        lines
    };
    let initial = calls(&direct);
    let indirect = calls("call i32 %");
    let call = indirect.iter().find(|line| line.contains("call i32 %")).unwrap();
    let staged = call.split_once('(').unwrap().1.split(", ").nth(3).unwrap().strip_prefix("ptr ").unwrap();
    let store = initial.iter().position(|s| s.starts_with("store ptr %") && s.ends_with(&format!("ptr {staged}"))).unwrap();
    let source = initial[store-1].split_once("load ptr, ptr ").unwrap().1;
    assert_ne!(source, staged);
    assert_eq!(initial[store+1], format!("store ptr zeroinitializer, ptr {source}"));
    assert!(initial[store+2..].iter().any(|line| line.contains(&direct)));
    assert!(indirect.iter().any(|line| *line == format!("store ptr zeroinitializer, ptr {staged}")));
    for (lines, needle, expected_releases) in [(initial, direct.as_str(), 1), (indirect, "call i32 %", 0)] {
        let result = lines.iter().find(|s| s.contains(needle)).unwrap().split_once(" = ").unwrap().0;
        let test = lines.iter().find(|s| s.ends_with(&format!("icmp eq i32 {result}, 1"))).unwrap()
            .split_once(" = ").unwrap().0;
        let jump = lines.last().unwrap().strip_prefix(&format!("br i1 {test}, label %")).unwrap();
        let (success, failure) = jump.split_once(", label %").unwrap();
        for (label, ok) in [(success, true), (failure, false)] {
            let mut current = label;
            let mut path = Vec::new();
            for _ in 0..blocks.len() {
                let part = &blocks[current];
                path.extend(part.iter().copied());
                if let Some(next) = part.last().unwrap().strip_prefix("br label %") {
                    current = next;
                } else { break; }
            }
            if ok && expected_releases == 1 {
                assert!(path.iter().any(|s| s.contains("call i32 %")));
            } else if ok {
                assert_eq!(path.last().copied(), Some("ret i32 1"));
                assert!(path.iter().any(|s| s.ends_with(", ptr %out")));
            } else {
                assert_eq!(path.last().copied(), Some("ret i32 0"));
                assert!(path.iter().any(|s| s.ends_with(", ptr %error")));
                assert!(!path.iter().any(|s| s.contains("call i32 %")));
                let releases: Vec<_> = path.iter().enumerate().filter(|(_,s)| s.contains("call void @lite_list_release(")).collect();
                assert_eq!(releases.len(), expected_releases);
                if expected_releases == 1 {
                    let (i, release) = releases[0];
                    let load = path[i-1];
                    assert!(load.ends_with(&format!("load ptr, ptr {staged}")));
                    assert_eq!(*release, format!("call void @lite_list_release(ptr {})", load.split_once(" = ").unwrap().0));
                }
            }
        }
    }
}
