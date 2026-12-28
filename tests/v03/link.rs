use super::*;

pub(super) const RESOURCES: &str = include_str!("resources.lite");

#[test]
fn a11_duo_and_cleanup_programs_check_without_gc() {
    Case::ast(MAIN).check();
    Case::ast(&MAIN.replace("ids[1..]", "ids[2..]")).check();
    Case::new(RESOURCES).check();
}

const HEAP: &str = "mutable type Node { mut int N; }
    pub int Allocate<T>(T x) { var p = shared Node(3); return p.N; }";
const BRIDGE: &str = "import heap; pub int Run() { return heap.Allocate([1]); }";
const ROOT: &str = "import bridge; int Main() { return bridge.Run(); }";

#[test]
fn a12_reachable_generic_allocation_has_a_cross_file_gc_path() {
    let case = Case::new(ROOT);
    case.write("heap.lite", HEAP);
    case.write("bridge.lite", BRIDGE);
    let ok = case.report(&["check", "main.lite"], 0);
    assert_eq!(ok["requires_gc"], true);
    let path = ok["gc_path"].as_array().unwrap();
    assert_eq!(path.len(), 3);
    for (step, (file, src, site)) in path.iter().zip([
        ("main.lite", ROOT, "bridge.Run()"),
        ("bridge.lite", BRIDGE, "heap.Allocate([1])"),
        ("heap.lite", HEAP, "shared Node(3)"),
    ]) {
        assert!(overlaps(&step["site"], file, src, site), "{step}");
    }
    let strict = case.report(&["check", "main.lite", "--no-gc"], 1);
    let d = &strict["diagnostics"][0];
    assert_eq!(d["code"], "E0501");
    assert_eq!(d["primary"], path[2]["site"]);
    assert_eq!(d["gc_path"], ok["gc_path"]);
    assert_eq!(
        strict["diagnostics"],
        case.report(&["build", "main.lite", "--no-gc"], 1)["diagnostics"]
    );
    case.write("main.lite", "import bridge; int Main() { return 0; }");
    case.check();
}

pub(super) fn diamond() -> Case {
    let case = Case::new(
        "import left; import right;
        int Main() { return left.Run() + right.Run(); }",
    );
    case.write(
        "base.lite",
        "mutable type Node { mut int N; }
        pub T Identity<T>(T x) { return x; }
        pub int UnusedHeap<T>(T x) { var p = shared Node(1); return p.N; }",
    );
    for (file, op) in [("left.lite", "+"), ("right.lite", "-")] {
        case.write(
            file,
            &format!(
                "import base;
            int Adjust<T>(T x, int n) {{ return n {op} 1; }}
            pub int Run() {{ let xs = base.Identity([21]); return Adjust(xs, xs[0]); }}"
            ),
        );
    }
    case
}

#[test]
fn a12_pure_list_computation_has_no_io_or_gc_dependency() {
    let report = diamond().report(&["check", "main.lite", "--no-gc"], 0);
    assert_eq!(report["io"], json!([]));
    assert_eq!(report["requires_gc"], false);
}
