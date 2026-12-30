// Linked only into the separate migration trials. No compiler symbols are rewritten.
#[allow(dead_code)]
mod v07 {
    use std::path::{Path, PathBuf};
    use serde_json::Value;

    // A failed assertion must still fail the test, but must not prevent
    // execution of otherwise safe, independently runnable program inputs.
    thread_local! {
        static FAILURES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    }
    pub struct Finish;
    impl Drop for Finish {
        fn drop(&mut self) {
            let count = FAILURES.with(|n| n.replace(0));
            if !std::thread::panicking() {
                assert_eq!(count, 0, "earlier failed assertions, see original panic messages");
            }
        }
    }
    pub fn retain_result(f: impl FnOnce()) {
        if std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)).is_err() {
            FAILURES.with(|n| n.set(n.get()+1));
        }
    }

    pub fn manifest(dir: &Path) -> Value {
        let value: Value = serde_json::from_slice(&std::fs::read(dir.join("instances.json")).unwrap()).unwrap();
        if let Some(rows) = value.as_array() {
            // Legacy files store the public declaration and emitted symbol.
            // Only this private lookup translates them to the layout below.
            let mut seen = std::collections::BTreeSet::new();
            let mut defs = Vec::new();
            for row in rows {
                let name = row["declaration"].as_str().unwrap();
                let symbol = row["symbol"].as_str().unwrap();
                if let Some(id) = symbol.strip_prefix("F.") {
                    let id = id.parse::<u64>().unwrap();
                    assert!(seen.insert(id));
                    defs.push(serde_json::json!({"id": id, "name":name.rsplit('.').next().unwrap(),
                                                  "source":{"file":row["site"]["file"]}}));
                }
            }
            return serde_json::json!({"instances": defs});
        }
        assert_eq!(value["version"], 2);
        assert_eq!(value["backend"], "selfhost");
        assert_eq!(value["abi"], "lite-win64-6");
        assert_eq!(value["mir"]["verified"], true);
        let rows = value["instances"].as_array().unwrap();
        let mut seen = std::collections::BTreeSet::new();
        for row in rows {
            let id = row["id"].as_u64().unwrap();
            assert!(seen.insert(id));
            assert!(!row["name"].as_str().unwrap().is_empty());
        }
        for edge in value["edges"].as_array().unwrap() {
            for key in ["from", "to"] {
                assert!(seen.contains(&edge[key].as_u64().unwrap()));
            }
        }
        value
    }

    pub fn symbols(dir: &Path, ir: &str, name: &str) -> Vec<String> {
        let meta = manifest(dir);
        let mut matches = Vec::new();
        for row in meta["instances"].as_array().unwrap().iter().filter(|r| r["name"] == name) {
            let symbol = format!("@F.{}(", row["id"].as_u64().unwrap());
            let defs = ir.lines().filter(|line| line.starts_with("define ") && line.contains(&symbol)).count();
            assert_eq!(defs, 1, "{name} {symbol}");
            matches.push(symbol);
        }
        matches
    }

    pub fn symbol(dir: &Path, ir: &str, name: &str) -> String {
        let mut all = symbols(dir, ir, name);
        assert_eq!(all.len(), 1, "{name} {all:?}");
        all.pop().unwrap()
    }

    pub fn member(dir: &Path, obj: &str, probe: bool, compiled: bool, linked: bool) {
        let map = String::from_utf8_lossy(&std::fs::read(dir.join("program.map")).unwrap()).to_ascii_lowercase();
        let archive = match (obj, probe) {
            ("program.obj", _) => "",
            ("gc.obj", true) => "lite_gc_test",
            ("gc.obj", false) => "lite_gc",
            (_, true) => "lite_rt_test",
            (_, false) => "lite_rt",
        };
        let mut found = false;
        let mut direct = false;
        for item in map.split_whitespace() {
            let (lib, name) = item.rsplit_once(':').unwrap_or(("", item));
            if name != obj { continue; }
            // CRT members with the same basename are not runtime evidence.
            if !lib.is_empty() && !lib.starts_with("lite_") { continue; }
            if lib.is_empty() {
                direct = true;
            } else {
                assert_eq!(lib, archive, "{obj}: wrong archive");
            }
            found = true;
        }
        assert_eq!(found, linked, "{obj}: retained in map");
        let staged = dir.join(obj);
        if direct || obj == "program.obj" || obj == "gc.obj"
            || map.split_whitespace().any(|word| word == "core.obj") {
            assert_eq!(dir.join(obj).is_file(), compiled, "{obj}");
        }
        if compiled && obj != "program.obj" {
            let bytes = std::fs::read(object(archive, obj)).unwrap();
            assert!(!bytes.is_empty(), "{obj}: empty member");
            if staged.exists() {
                assert!(std::fs::read(staged).unwrap() == bytes, "{obj}: archive bytes differ");
            }
        } else if !compiled {
            assert!(!staged.exists(), "{obj}: unexpected object");
        }
    }

    fn object(archive: &str, obj: &str) -> PathBuf {
        PathBuf::from(env!("V_MEMBERS")).join(archive).join(obj)
    }

    pub fn roots(ir: &str, gc: bool) {
        for op in ["push", "pop"] {
            let instruction = format!("call void @lite_gc_{op}(");
            assert_eq!(ir.contains(&instruction), gc, "{instruction}");
        }
    }
}
