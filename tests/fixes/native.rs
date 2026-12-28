use super::*;

fn execute(case: &Case, status: i32, stdout: &[u8]) {
    run(
        Command::new(LITE)
            .current_dir(case.dir())
            .args(["build", MAIN, "--no-gc"]),
        0,
    );
    let out = run(
        Command::new(case.dir().join("main.exe")).current_dir(case.dir()),
        status,
    );
    assert_eq!(out.stdout, stdout);
    assert!(out.stderr.is_empty(), "{out:?}");
}

#[test]
#[ignore = "requires Windows x64, LLVM and MSVC"]
fn a17_sample_exits_three_after_fix_itself_exits_zero() {
    let case = edits::example();
    case.apply(0);
    execute(&case, 3, b"");
}

#[test]
#[ignore = "requires Windows x64, LLVM and MSVC"]
fn a17_success_and_failure_evaluate_argument_and_call_once_in_order() {
    let case = migration::legacy();
    case.apply(0);
    execute(&case, 0, b"arg\nread\narg\nread\n42 7\n");
}

#[test]
#[ignore = "requires Windows x64, LLVM and MSVC"]
fn a17_optional_chain_short_circuits_and_arithmetic_binds_before_coalescing() {
    let case = Case::new(migration::OPTIONAL);
    case.apply(0);
    execute(&case, 0, b"read\nread\nread\n42 7\n");
}

#[test]
#[ignore = "requires Windows x64, LLVM and MSVC"]
fn a17_type_correct_divisors_have_distinct_observable_results() {
    for (value, status) in [(2, 6), (3, 4)] {
        let case = Case::new(&edits::DIVISOR.replace("= ;", &format!("= {value};")));
        execute(&case, status, b"");
    }
}
