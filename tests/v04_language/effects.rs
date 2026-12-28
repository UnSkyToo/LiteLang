use super::*;

pub(super) fn provider(entry: &str) -> Case {
    let src = include_str!("providers.lite");
    Case::new(&format!("{src}\nint Main() {{ return {entry}(); }}"))
}

pub(super) const GC: &str = "
    interface Compute { int Run(); }
    mutable type Node { mut int N; mut Shared<Node>? Next; }
    type Pure : Compute {
        int Value;
        pub int Run() { return this.Value; }
    }
    type Heap : Compute {
        int Value;
        pub int Run() {
            var first = shared Node(this.Value, null);
            var second = shared Node(2, first);
            first.Next = second;
            return first.N + second.N;
        }
    }
    int Call<T>(T item) where T : Compute { return item.Run(); }
    int Main() { return Call(Heap(40)); }";

#[test]
fn a11_only_a_concrete_disk_call_has_file_effects() {
    for (entry, effects) in [
        ("FromDisk", json!(["fs.read"])),
        ("FromMemory", json!([])),
        ("Both", json!(["fs.read"])),
    ] {
        let case = provider(entry);
        let check = case.report(&["check", "main.lite", "--no-gc"], 0);
        assert_eq!(check["io"], json!([]));
        assert_eq!(check["effects"], effects);
        let api = case.report(&["api", "main.lite", "--no-gc"], 0);
        let functions = &api["functions"];
        assert_eq!(named(functions, "Main")["effects"], effects);
        assert_eq!(named(functions, "Main")["conditional_effects"], json!([]));
        // Only reachable specializations must have concrete summaries.
        if entry != "FromDisk" {
            assert_eq!(named(functions, "FromMemory")["effects"], json!([]));
        }
        if entry != "FromMemory" {
            assert_eq!(named(functions, "FromDisk")["effects"], json!(["fs.read"]));
        }
        let load = named(functions, "Load");
        assert_eq!(load["effects"], json!([]));
        assert_eq!(load["conditional_effects"], json!(["SourceProvider.Read"]));
        assert_eq!(load["throws"], "fs.FsError");
        for (name, expected) in [("Memory", json!([])), ("Disk", json!(["fs.read"]))] {
            let ty = named(&api["types"], name);
            let read = named(&ty["methods"], "Read");
            assert_eq!(read["effects"], expected);
            assert_eq!(read["receiver"], "read");
            assert_eq!(read["throws"], load["throws"]);
        }
    }
}

#[test]
fn a11_indirect_gc_rejection_precedes_the_backend_and_tracks_actual_dispatch() {
    let case = Case::new(GC);
    let report = case.report(&["check", "main.lite"], 0);
    assert_eq!(report["requires_gc"], true);
    let path = report["gc_path"].as_array().unwrap();
    assert_eq!(path.len(), 3, "{path:?}");
    for (step, site) in path.iter().zip([
        "Call(Heap(40))",
        "item.Run()",
        "shared Node(this.Value, null)",
    ]) {
        assert!(at(&step["site"], GC, site), "{step}");
    }
    let strict = case.report(&["check", "main.lite", "--no-gc"], 1);
    let error = &strict["diagnostics"][0];
    assert_eq!(error["code"], "E0501");
    assert_eq!(error["primary"], path[2]["site"]);
    assert_eq!(error["gc_path"], report["gc_path"]);
    let failed = case.report(&["build", "main.lite", "--no-gc"], 1);
    assert_eq!(failed["diagnostics"], strict["diagnostics"]);

    Case::new(&GC.replace("Heap(40)", "Pure(42)")).check();
}
