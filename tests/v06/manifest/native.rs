use super::*;
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

fn build_probe(root: &Path) -> PathBuf {
    for module in [
        "semantics/source",
        "semantics/builtin",
        "semantics/merge",
        "syntax/ast",
        "syntax/parse",
        "syntax/scanner",
    ] {
        let dst = root.join("src").join(module);
        fs::create_dir_all(&dst).unwrap();
        for file in fs::read_dir(Path::new("selfhost/src").join(module)).unwrap() {
            let file = file.unwrap();
            if file.path().extension().is_some_and(|ext| ext == "lite") {
                fs::copy(file.path(), dst.join(file.file_name())).unwrap();
            }
        }
    }
    fs::create_dir(root.join("src/probe")).unwrap();
    fs::write(root.join("src/probe/main.lite"), include_str!("main.lite")).unwrap();
    fs::write(
        root.join("lite.toml"),
        "[project]\nname=\"test\"\nsource=\"src\"\n[targets]\nprobe=\"probe\"\n",
    )
    .unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_lite"))
        .args(["build", "--project", "lite.toml", "--no-gc", "--json"])
        .current_dir(root)
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    root.join(report["output"].as_str().unwrap())
}

#[test]
#[ignore = "Windows x64 native toolchain"]
fn independent_litelang_parser_and_disk_loading() {
    let root = directory("probe");
    let exe = build_probe(&root);
    let run = |args: &[&str], input: &str, status: i32| {
        let mut child = Command::new(&exe)
            .current_dir(&root)
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(input.as_bytes())
            .unwrap();
        let output = child.wait_with_output().unwrap();
        assert_eq!(
            output.status.code(),
            Some(status),
            "{args:?} {input:?} {output:?}"
        );
        assert!(output.stderr.is_empty(), "{output:?}");
        String::from_utf8(output.stdout).unwrap()
    };
    let entries = "lib/src app cmd.app z cmd.z\n";
    for &(suffix, profile, optimize, no_gc, expected) in CASES {
        let (mode, input, prefix) = match suffix {
            Some(extra) => ("project", format!("{OLD}{extra}"), entries),
            None => ("file", String::new(), ""),
        };
        let flag = if no_gc { "yes" } else { "no" };
        let result = run(&[mode, "", profile, optimize, flag], &input, 0);
        assert_eq!(
            result,
            format!("{prefix}windows-x64 {expected}\n"),
            "{input}"
        );
    }
    for &(before, line, token) in BAD {
        let input = format!("{OLD}{before}{line}\r\n");
        let at = OLD.len() + before.len() + line.rfind(token).unwrap();
        let reason = run(&["project", "", "dev", "speed", "no"], &input, 2);
        assert!(
            reason.starts_with(&format!("lite.toml byte {at} ")),
            "{input:?} {reason}"
        );
    }
    let text = format!("{OLD}{FULL}");
    assert_eq!(
        run(&["project", "windows-x64", "release", "", "no"], &text, 0),
        format!("{entries}windows-x64 release size true\n")
    );
    for &(machine, profile, optimize, flag) in BAD_FLAGS {
        let result = run(&["project", machine, profile, optimize, "no"], &text, 2);
        assert_eq!(result, format!("{entries}invalid {flag}\n"));
    }
    fs::create_dir_all(root.join("lib/src/cmd/app")).unwrap();
    fs::write(
        root.join("lib/src/cmd/app/main.lite"),
        "int Main() { return 42; }",
    )
    .unwrap();
    fs::write(root.join("lite.toml"), &text).unwrap();
    let load = ["--project", "lite.toml", "--target", "app"];
    assert_eq!(run(&load, &text, 0), "cmd.app\n");
    assert_eq!(run(&load, OLD, 2), "manifest changed during build\n");
    assert_eq!(
        run(
            &["--project", "lite.toml", "--target", "app", "--all-targets"],
            &text,
            2
        ),
        "unknown, duplicate or conflicting resolver arguments\n"
    );
    assert_eq!(
        run(&["--project", "lite.toml"], &text, 2),
        "choose --target or --all-targets\n"
    );
    fs::remove_dir_all(root).unwrap();
}
