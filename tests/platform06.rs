//! Hand-written A19-A21 callers, also run as native executables by platform/run.ps1.
use lite::{check, codegen, platform, project};

fn ir(source: &str, expected: &[&str]) -> String {
    let checked = check(source, true).unwrap();
    assert_eq!(checked.deps.effects("Main"), expected);
    assert!(!checked.deps.requires_gc("Main"));
    let plan = &checked.native;
    codegen::emit_project(
        &plan.program,
        &plan.facts,
        &plan.reachable,
        &checked.sources,
        true,
        !checked.deps.io("Main").is_empty(),
    )
    .unwrap()
}

#[test]
fn byte_operations_are_checked_library_code() {
    let text = ir(include_str!("v06/platform/binary.lite"), &[]);
    assert!(!text.contains("@lite_fs_"));
    assert!(text.contains("@F.std$binary$ReadI32LE"));
    assert!(text.contains("@F.std$binary$AppendI32LE"));
}

#[test]
fn file_resources_use_their_own_release_helpers() {
    let text = ir(
        include_str!("v06/platform/files.lite"),
        &[
            "env.cwd",
            "fs.list",
            "fs.publish",
            "fs.read",
            "fs.remove",
            "fs.write",
        ],
    );
    for (resource, symbol) in [
        ("FileWriter", "lite_fs_drop_writer"),
        ("TempDir", "lite_fs_drop_temp_dir"),
        ("FileLock", "lite_fs_drop_lock"),
    ] {
        let key = format!("std$fs${resource}");
        assert_eq!(platform::resource_drop(&key), Some(symbol));
        let definition = format!("define internal void @release.{key}(ptr %obj)");
        let helper = text
            .split_once(&definition)
            .unwrap()
            .1
            .split_once("\n}")
            .unwrap()
            .0;
        assert!(helper.contains(&format!("call void @{symbol}(ptr %obj)")));
        assert!(!helper.contains("@lite_drop("));
        assert!(!text.contains(&format!("@retain.{key}(")));
    }
    assert!(text.contains("call void @lite_fs_temp_path("));
    assert!(text.contains("call i32 @lite_fs_commit("));
    assert!(text.contains("call i32 @lite_fs_write_bytes("));
}

#[test]
fn explicit_environment_and_process_effects() {
    let text = ir(
        include_str!("v06/platform/process.lite"),
        &["env.args", "env.cwd", "env.read", "process.run"],
    );
    for symbol in [
        "lite_env_get",
        "lite_env_executable_path",
        "lite_process_run",
    ] {
        assert!(text.contains(&format!("call i32 @{symbol}(")));
        assert!(text.contains(&format!("declare i32 @{symbol}(")));
    }
}

#[test]
fn reject_untrusted_construction_and_invalid_ownership() {
    for (source, code, token) in [
        (
            include_str!("v06/platform/forged.lite"),
            "E0604",
            "RawCommit",
        ),
        (
            include_str!("v06/platform/construct.lite"),
            "E0604",
            "FileWriter",
        ),
        (include_str!("v06/platform/private.lite"), "E0604", "Handle"),
        (include_str!("v06/platform/reuse.lite"), "E0205", "writer"),
        (include_str!("v06/platform/borrow.lite"), "E0204", "writer"),
    ] {
        let failures = check(source, true).unwrap_err();
        assert_eq!(failures.len(), 1, "{failures:?}");
        let at = source.rfind(token).unwrap();
        assert!(
            failures.iter().any(|d| d.code == code
                && d.primary.file == 0
                && d.primary.start == at
                && d.primary.end == at + token.len()),
            "{failures:?}"
        );
    }
}

#[test]
fn replacing_an_embedded_module_cannot_authorize_a_call() {
    struct Empty;
    impl project::Provider for Empty {
        fn sibling(&self, _: &str) -> std::io::Result<Vec<u8>> {
            unreachable!()
        }
    }
    for module in ["std.fs", "std.process", "std.env"] {
        let original = project::standard(module).unwrap();
        lite::check_project(module, true, true).unwrap();
        let path = format!("{module}.lite");
        let err = lite::check_sources(&path, original.as_bytes(), &Empty, true, true).unwrap_err();
        let lite::ProjectError::Source(_, diagnostics) = err else {
            panic!("{err:?}")
        };
        assert!(diagnostics.iter().any(|d| d.code == "E0604"));
    }
}
