use super::*;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};

fn msvc(tool: &str) -> Command {
    find_msvc_tools::find("x86_64-pc-windows-msvc", tool).unwrap()
}

impl Case {
    fn artifacts(&self) -> PathBuf {
        self.dir.join(".lite").join(&self.name)
    }

    fn exe(&self) -> PathBuf {
        self.dir.join(format!("{}.exe", self.name))
    }

    fn build(&self, gc: bool, io: bool, probe: bool) -> String {
        let mut cmd = self.command("build");
        if !gc {
            cmd.arg("--no-gc");
        }
        if probe {
            cmd.arg("--test-runtime");
        }
        let status = report(&mut cmd, 0);
        assert_eq!(status["requires_gc"], gc);
        assert_eq!(status["output"], format!("{}.exe", self.name));
        let dir = self.artifacts();
        let ir = fs::read_to_string(dir.join("program.ll")).unwrap();
        let map = String::from_utf8_lossy(&fs::read(dir.join("program.map")).unwrap())
            .to_ascii_lowercase();
        for (obj, expected) in [
            ("program.obj", true),
            ("core.obj", true),
            ("list.obj", false),
            ("table.obj", false),
            ("io.obj", io),
            ("fs.obj", false),
            ("args.obj", false),
            ("gc.obj", gc),
        ] {
            assert_eq!(dir.join(obj).is_file(), expected, "{obj}");
            // Exclude similarly named CRT members such as lowio.obj.
            assert_eq!(
                map.split_whitespace().any(|item| item == obj),
                expected,
                "{obj}"
            );
        }
        assert_eq!(map.contains("lite_gc_"), gc);
        assert_eq!(map.contains("lite_io_") || map.contains("lite_print"), io);
        assert_eq!(ir.contains("lite_gc_"), gc);
        assert_eq!(ir.contains("%Root"), gc);
        assert_eq!(ir.contains("@lite_io_") || ir.contains("@lite_print"), io);
        assert_eq!(ir.contains("call void @lite_report("), probe);
        assert_eq!(ir.contains("call void @lite_gc_probe("), probe && gc);
        ir
    }

    // Only the explicitly supplied objects and MSVC's system libraries are available.
    fn relink(&self, objects: &[&str]) -> PathBuf {
        let dir = self.artifacts();
        run(
            msvc("link.exe")
                .current_dir(&dir)
                .args([
                    "/NOLOGO",
                    "/MACHINE:X64",
                    "/SUBSYSTEM:CONSOLE",
                    "/INCREMENTAL:NO",
                    "/OPT:REF",
                    "/OUT:relinked.exe",
                    "program.obj",
                ])
                .args(objects),
            0,
        );
        dir.join("relinked.exe")
    }
}

// All programs here emit short, bounded output. Kill runaway loops, including
// accidental repeats of a match subject whose evaluation advances a cursor.
fn execute(exe: &Path, input: &[u8], code: i32, stdout: &str) -> String {
    let mut child = Command::new(exe)
        .current_dir(exe.parent().unwrap())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(input).unwrap();
    let start = Instant::now();
    while child.try_wait().unwrap().is_none() {
        if start.elapsed() > Duration::from_secs(10) {
            let _ = child.kill();
            let _ = child.wait();
            panic!("timeout: {exe:?} {input:?}");
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    let out = child.wait_with_output().unwrap();
    assert_eq!(out.status.code(), Some(code), "{exe:?} {input:?}\n{out:?}");
    assert_eq!(out.stdout, stdout.as_bytes(), "{exe:?} {input:?}\n{out:?}");
    String::from_utf8(out.stderr).unwrap()
}

fn probes(stderr: &str) -> Vec<usize> {
    let mut lines = stderr.lines();
    let report = lines.next_back().expect("missing allocation probe");
    let calls = report
        .strip_prefix("lite:alloc calls=")
        .and_then(|s| s.strip_suffix(" live=0"))
        .unwrap_or_else(|| panic!("resources not balanced: {stderr}"));
    assert!(calls.parse::<usize>().unwrap() > 0, "{stderr}");
    lines
        .map(|line| line.strip_prefix("lite:gc live=").unwrap().parse().unwrap())
        .collect()
}

fn balanced(source: &str, stdout: &str) {
    let case = Case::new("main", source);
    case.build(false, true, true);
    let stderr = execute(&case.exe(), b"", 0, stdout);
    assert!(probes(&stderr).is_empty(), "{stderr}");
}

#[test]
#[ignore = "requires LLVM and MSVC"]
fn a10_recursive_propagation_keeps_only_the_active_payload() {
    balanced(
        r#"
        enum Fault { Message(string), Number(int) }
        int Descend(int depth) throws Fault {
            if (depth == 0) { throw Fault.Message("deep" + " error"); }
            return 1 + Descend(depth - 1)?;
        }
        int Main() {
            match (Descend(2048)) {
                Ok(_) => { return 1; }
                Err(failure) => {
                    match (failure) {
                        Fault.Message(s) => { print(s); return 0; }
                        Fault.Number(_) => { return 2; }
                    }
                }
            }
        }
        "#,
        "deep error\n",
    );
}

#[test]
#[ignore = "requires LLVM and MSVC"]
fn a02_duo_relinks_without_gc_and_private_symbols_do_not_collide() {
    let case = modules::duo();
    case.build(false, true, false);
    assert_eq!(execute(&case.exe(), b"", 0, "3\n"), "");
    let exe = case.relink(&["core.obj", "io.obj"]);
    assert_eq!(execute(&exe, b"", 0, "3\n"), "");
    let case = modules::diamond();
    case.build(false, true, false);
    assert_eq!(execute(&case.exe(), b"", 124, "Z!\n"), "");
}

#[test]
#[ignore = "requires LLVM and MSVC"]
fn a03_enum_copy_and_single_evaluation() {
    balanced(flow::ENUMS, "1\nAb中\n255\n3\n");
}

#[test]
#[ignore = "requires LLVM and MSVC"]
fn a04_yield_return_short_circuit_and_move_balance() {
    balanced(
        flow::BLOCKS,
        "256 256 256 256\n301 301 301 301\nearly!\na\ntook!\nabc2\n",
    );
}

#[test]
#[ignore = "requires LLVM and MSVC"]
fn a05_explicit_and_mapped_errors_preserve_origin_and_stop_after_failure() {
    balanced(
        flow::ERRORS,
        concat!(
            "file1file2 2\nfile1file2 2\nok\nfile1\n",
            "config same error 17 1\nconfig same error 17 1\nsame error\nfile1\n",
            "source same error 17 2\nsource same error 17 2\nok\nfile1\n"
        ),
    );
}

#[test]
#[ignore = "requires LLVM and MSVC"]
fn a06_all_bytes_match_ascii_and_promote_unsigned_without_io_or_gc() {
    let case = Case::new("bytes", &text::all_bytes());
    case.build(false, false, false);
    assert_eq!(execute(&case.exe(), b"", 0, ""), "");
    assert_eq!(execute(&case.relink(&["core.obj"]), b"", 0, ""), "");
}

#[test]
#[ignore = "requires LLVM and MSVC"]
fn a06_scalar_and_byte_constructors_retain_invalid_values_and_encode_valid_ones() {
    use std::fmt::Write;
    let mut expected =
        String::from("bad -1\nbyte 0 0 1 0\nbyte 255 255 256 -255\nbad 256\nbad -1\n");
    for value in [
        0, 255, 20013, 128161, 55295, 55296, 57343, 57344, 1114111, 1114112,
    ] {
        match char::from_u32(value) {
            Some(c) => writeln!(expected, "char {value} {} {c} {c}", c.len_utf8()).unwrap(),
            None => writeln!(expected, "bad {value}").unwrap(),
        }
    }
    balanced(text::SCALARS, &expected);
}

#[test]
#[ignore = "requires LLVM and MSVC"]
fn a07_owned_bytes_survive_source_cleanup_and_include_zero() {
    balanced(text::VIEWS, "中\0💡\n中💡\n");
}

#[test]
#[ignore = "requires LLVM and MSVC"]
fn a07_dynamic_ranges_are_checked_before_access() {
    let source = r#"import std.io;
int Test(string pair) {
    let s = "A中💡Z";
    let a = pair.ByteAt(0) - b'0';
    let b = pair.ByteAt(1) - b'0';
    if (pair.ByteLength == 3) {
        print(s.SliceBytes(a, b));
        return 0;
    }
    let v = s.ViewBytes(a, b);
    if (!s.IsBoundary(a) || !s.IsBoundary(b)) { return 3; }
    print(v.ToOwned());
    print(s.SliceBytes(a, b));
    return 0;
}
int Main() {
    return match (io.ReadStdinUtf8()) { Ok(pair) => Test(pair), Err(_) => 2 };
}"#;
    let case = Case::new("ranges", source);
    case.build(false, true, false);
    let check = |a: u8, b: u8, valid: Option<&str>| {
        // A failing view terminates the process, so also exercise the owned
        // slice directly in a second invocation for each pair.
        for (input, line) in [(&[a, b][..], 10), (&[a, b, b's'][..], 7)] {
            if let Some(s) = valid {
                let expected = format!("{s}\n").repeat(if input.len() == 3 { 1 } else { 2 });
                assert_eq!(execute(&case.exe(), input, 0, &expected), "");
            } else {
                let err = execute(&case.exe(), input, 1, "");
                assert!(
                    err.contains(&format!("lite: {line}:")) && err.contains("UTF-8"),
                    "{input:?}\n{err}"
                );
            }
        }
    };
    for a in 0..=9 {
        for b in a..=9 {
            check(b'0' + a, b'0' + b, text::SAMPLE.get(a as usize..b as usize));
        }
    }
    for [a, b] in [*b"/1", *b"0:", *b"84"] {
        check(a, b, None);
    }
}

#[test]
#[ignore = "requires LLVM and MSVC"]
fn a07_hot_view_path_has_no_allocations_text_copies_or_reference_counts() {
    let case = Case::new(
        "hot",
        r#"
        bool EqualWord(StringView v) { return v.Equals("let"); }
        bool Forward(StringView v) { let alias = v; return EqualWord(alias); }
        int Repeat(string s) {
            var i = 0;
            while (i < 4096) {
                let word = s.ViewBytes(1,4);
                if (!Forward(word)) { return 1; }
                i += 1;
            }
            return 0;
        }
        int Main() { let source = "x" + "let!"; return Repeat(source); }
    "#,
    );
    let ir = case.build(false, false, true);
    for name in ["EqualWord", "Forward", "Repeat"] {
        let body = ir
            .split("define ")
            .find(|f| {
                f.lines()
                    .next()
                    .is_some_and(|sig| sig.contains(&format!("@F.{name}(")))
            })
            .unwrap_or_else(|| panic!("missing IR for {name}"))
            .split_once("\n}")
            .unwrap()
            .0;
        for call in [
            "@lite_retain(",
            "@lite_release(",
            "@lite_owned(",
            "@lite_concat(",
        ] {
            assert!(!body.contains(call), "{name}: {body}");
        }
    }
    // The kit ships a prebuilt core. Compile its source with a larger exit
    // probe. The only allocation and five copied bytes belong to x + let!.
    let dir = case.artifacts();
    for name in ["core.c", "lite.h"] {
        let runtime = Path::new(env!("CARGO_MANIFEST_DIR")).join("runtime");
        fs::copy(runtime.join(name), dir.join(name)).unwrap();
    }
    fs::write(
        dir.join("cost.c"),
        r#"
        #define lite_report original_report
        #include "core.c"
        #undef lite_report
        void lite_report(void) {
            fprintf(stderr, "alloc=%llu copied=%llu\n",
                lite_test_allocations(), lite_test_copied_bytes());
            original_report();
        }
    "#,
    )
    .unwrap();
    run(
        msvc("cl.exe").current_dir(&dir).args([
            "/nologo",
            "/c",
            "/std:c11",
            "/utf-8",
            "/O2",
            "/MT",
            "/DLITE_TEST",
            "cost.c",
        ]),
        0,
    );
    let stderr = execute(&case.relink(&["cost.obj"]), b"", 0, "");
    let lines: Vec<_> = stderr.lines().collect();
    assert_eq!(lines, ["alloc=1 copied=5", "lite:alloc calls=1 live=0"]);
}

#[test]
#[ignore = "requires LLVM and MSVC"]
fn a10_same_scope_releases_resources_on_every_exit() {
    balanced(
        flow::EXITS,
        "normal!.\nm1local!.\nthrowlocal!\npropagate!\nm4\nlocal!.\n",
    );
}

#[test]
#[ignore = "requires LLVM and MSVC"]
fn a10_tracing_releases_only_live_payloads_and_dead_modules_leave_no_runtime() {
    let case = modules::gc_case();
    case.build(true, true, true);
    let stderr = execute(&case.exe(), b"", 0, "old!\nnew!\n");
    let samples = probes(&stderr);
    assert!(samples.contains(&2), "{stderr}");
    assert_eq!(samples.last(), Some(&0), "{stderr}");
    case.module("main.lite", modules::UNREACHABLE);
    let ir = case.build(false, false, false);
    assert!(!ir.contains("Allocate("));
    assert_eq!(execute(&case.relink(&["core.obj"]), b"", 0, ""), "");
}
