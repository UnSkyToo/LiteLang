use super::*;
use std::path::PathBuf;

const IR: &str = "target triple = \"x86_64-pc-windows-msvc\"\ndefine i32 @main() { ret i32 0 }\n";

fn scratch() -> PathBuf {
    use std::time::{SystemTime, UNIX_EPOCH};
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("target/v06/native")
        .join(format!("unit-{}-{stamp}", std::process::id()));
    fs::create_dir_all(&path).unwrap();
    path
}

#[test]
fn stale_object_or_wrong_triple_stops_before_tool_start() {
    let dir = scratch();
    let stale = dir.join("program.obj");
    write(&stale, b"old").unwrap();
    let tools = Toolchain::default();
    let opts = Options::default();
    let error = object(&dir, IR, &tools, &opts).unwrap_err();
    assert!(error.contains("program.obj"), "{error}");
    assert_eq!(read(&stale).unwrap(), b"old");
    assert!(verify(&dir, &IR.replace("x86_64", "i686"), &tools, &opts).is_err());
    assert!(!dir.join("program.ll").exists());
    fs::remove_file(stale).unwrap();
    fs::remove_dir(dir).unwrap();
}

#[test]
fn truncated_headers_and_invalid_offsets_are_rejected() {
    let opts = Options::default();
    for n in 0..96 {
        let mut data = vec![255; n];
        assert!(binary::image(&data, None).is_err());
        data.extend_from_slice(&[0; 20]);
        data[..2].copy_from_slice(&[0x64, 0x86]);
        data[16..18].fill(0);
        assert!(binary::object(&data, &opts).is_err());
    }
}

#[cfg(windows)]
#[test]
#[ignore = "requires LLVM and MSVC"]
fn invalid_ir_empty_tool_and_corrupt_object_cannot_advance() {
    let root = scratch();
    let kit = std::env::var_os("LITE_TOOLCHAIN")
        .map(PathBuf::from)
        .unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("target/toolchain"));
    let mut tools = Toolchain::default();
    tools.opt = kit.join("bin/opt.exe");
    tools.llc = kit.join("bin/llc.exe");
    tools.runtime = kit.join("lib/lite_rt.lib");
    let linker = find_msvc_tools::find("x86_64-pc-windows-msvc", "link.exe").unwrap();
    tools.link = linker.get_program().into();
    tools.lib = linker
        .get_envs()
        .find(|(k, _)| k.eq_ignore_ascii_case("lib"))
        .and_then(|(_, v)| v)
        .map(ToOwned::to_owned)
        .or_else(|| std::env::var_os("LIB"))
        .unwrap();
    let opts = Options {
        optimize: "speed".into(),
        ..Options::default()
    };
    let stage = |name: &str| {
        let p = root.join(name);
        fs::create_dir(&p).unwrap();
        p
    };
    let bad = stage("dominance");
    let invalid = format!(
        "{IR}\ndefine i32 @NotDominated(i1 %c) {{
entry:
  br i1 %c, label %yes, label %join
yes:
  %x = add i32 20, 22
  br label %join
join:
  ret i32 %x
}}\n"
    );
    let error = object(&bad, &invalid, &tools, &opts).unwrap_err();
    assert!(error.contains("does not dominate"), "{error}");
    assert!(!bad.join("program.obj").exists());
    let incomplete = stage("truncated");
    assert!(verify(&incomplete, IR.trim_end_matches("}\n"), &tools, &opts).is_err());

    let dir = stage("valid");
    object(&dir, IR, &tools, &opts).unwrap();
    let mut bytes = read(&dir.join("program.obj")).unwrap();
    let separate = stage("link-only");
    write(&separate.join("program.obj"), &bytes).unwrap();
    link(&separate, &tools, &opts).unwrap();
    let noop = separate.join("program.exe");
    assert!(Command::new(&noop).status().unwrap().success());
    // The linker's PDB must identify this exact image. Use its real MSF
    // directory and change only the CodeView GUID in a private PE copy.
    let debug = stage("debug-id");
    write(&debug.join("program.obj"), &bytes).unwrap();
    run(
        &debug,
        "debug-id",
        command(&tools.link).env("LIB", &tools.lib).args([
            "/NOLOGO",
            "/MACHINE:X64",
            "/SUBSYSTEM:CONSOLE",
            "/STACK:67108864",
            "/DEBUG:FULL",
            "/PDB:program.pdb",
            "/OUT:program.exe",
            "/INCREMENTAL:NO",
            "program.obj",
            "libcmt.lib",
            "kernel32.lib",
        ]),
    )
    .unwrap();
    let mut image = read(&debug.join("program.exe")).unwrap();
    let pdb = read(&debug.join("program.pdb")).unwrap();
    binary::image(&image, Some(&pdb)).unwrap();
    let rsds = image.windows(4).position(|s| s == b"RSDS").unwrap();
    image[rsds + 4] ^= 1;
    assert!(
        binary::image(&image, Some(&pdb))
            .unwrap_err()
            .contains("GUID")
    );
    let mut broken = tools.clone();
    broken.link = noop.clone();
    assert!(
        link(&dir, &broken, &opts)
            .unwrap_err()
            .contains("program.map")
    );
    broken.llc = noop.clone();
    let missing = stage("no-object");
    assert!(
        object(&missing, IR, &broken, &opts)
            .unwrap_err()
            .contains("program.obj")
    );
    broken.opt = noop;
    assert!(
        verify(&stage("no-ir"), IR, &broken, &opts)
            .unwrap_err()
            .contains("verified.ll")
    );
    bytes[0..2].copy_from_slice(&0x14cu16.to_le_bytes());
    let wrong = stage("i386");
    write(&wrong.join("program.obj"), &bytes).unwrap();
    assert!(link(&wrong, &tools, &opts).unwrap_err().contains("AMD64"));
    assert!(!wrong.join("program.exe").exists());
    eprintln!("kept {}", root.display());
}
