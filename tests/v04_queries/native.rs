use super::*;

fn build_and_run(case: &Case, target: Option<&str>, status: i32, stdout: &[u8]) {
    let mut build = Command::new(LITE);
    build.current_dir(&case.0).args(["build", "--no-gc"]);
    let exe = if let Some(name) = target {
        build.args(["--project", "lite.toml", "--target", name]);
        case.0.join(format!(".lite/{name}/{name}.exe"))
    } else {
        build.arg(MAIN);
        case.0.join("main.exe")
    };
    if exe.exists() {
        fs::remove_file(&exe).unwrap();
    }
    let built = build.output().unwrap();
    assert!(built.status.success(), "{build:?}\n{built:?}");
    let out = Command::new(exe).current_dir(&case.0).output().unwrap();
    assert_eq!(out.status.code(), Some(status), "{out:?}");
    assert_eq!(out.stdout, stdout);
    assert!(out.stderr.is_empty(), "{out:?}");
}

#[test]
#[ignore = "requires Windows x64, LLVM and MSVC"]
fn a15_documented_two_modules_really_return_42() {
    build_and_run(&navigation::sums(), None, 42, b"");
}

#[test]
#[ignore = "requires Windows x64, LLVM and MSVC"]
fn a17_body_only_trace_changes_stdout_even_when_exit_is_unchanged() {
    let case = navigation::sums();
    build_and_run(&case, None, 42, b"");
    case.write(
        "math.lite",
        "pub int Sum(int a, int b) { print(\"trace\"); return a + b; }\n",
    );
    build_and_run(&case, None, 42, b"trace\ntrace\n");
}

#[test]
#[ignore = "requires Windows x64, LLVM and MSVC"]
fn a18_both_programs_keep_their_exact_output_and_status_after_rename() {
    let case = Case::project();
    for after in [false, true] {
        if after {
            rename::advance(&case);
        }
        build_and_run(&case, Some("alpha"), 42, b"math.Next 12\n");
        build_and_run(&case, Some("beta"), 44, b"math.Next\n");
    }
}
