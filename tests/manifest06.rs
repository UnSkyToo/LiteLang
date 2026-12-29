//! A23. Both implementations are checked against the same handwritten cases.
use lite::workspace::{BuildOptions, Overlay, Request, Snapshot, parse_manifest, snapshot};
use std::fs;
use std::path::PathBuf;

#[cfg(all(windows, target_arch = "x86_64"))]
#[path = "v06/manifest/native.rs"]
mod native;

const OLD: &str = "\u{feff}# 中文🦀\r\n[targets]\r\nz=\"cmd.z\"\r\napp=\"cmd.app\"\r\n[project]\r\nname=\"demo\"\r\nsource=\"lib/src\"\r\n";
const FULL: &str = "[profile.release]\r\noptimize=\"size\"\r\n[build] # 构建\r\nplatform\t= \"windows-x64\"\r\ngc=\"forbid\"\r\n[profile.dev]\r\noptimize=\"speed\"";
const AUTO: &str = "[build]\ngc=\"auto\"\n[profile.release]\noptimize=\"fast-build\"\n";

// None denotes file mode. The empty suffix denotes the old manifest.
// Columns are manifest suffix, CLI profile, CLI optimize, --no-gc, expected.
type Case = (
    Option<&'static str>,
    &'static str,
    &'static str,
    bool,
    &'static str,
);
const CASES: &[Case] = &[
    (None, "", "", false, "legacy legacy false"),
    (None, "dev", "", true, "dev fast-build true"),
    (None, "release", "", false, "release speed false"),
    (None, "", "size", false, "legacy size false"),
    (Some(""), "", "", false, "legacy legacy false"),
    (Some(""), "dev", "", false, "dev fast-build false"),
    (Some(""), "release", "size", true, "release size true"),
    (Some(AUTO), "", "", true, "legacy legacy true"),
    (Some(AUTO), "release", "", false, "release fast-build false"),
    (Some(AUTO), "dev", "", false, "dev fast-build false"),
    (Some(FULL), "", "", false, "legacy legacy true"),
    (Some(FULL), "dev", "", false, "dev speed true"),
    (Some(FULL), "release", "", true, "release size true"),
    (Some(FULL), "release", "speed", false, "release speed true"),
    (
        Some(FULL),
        "dev",
        "fast-build",
        false,
        "dev fast-build true",
    ),
];

// Valid prefix, first bad line, location within that line for the LiteLang
// point diagnostic. Rust keeps its original whole-line half-open spans.
const BAD: &[(&str, &str, &str)] = &[
    ("", " [build] # empty", "[build]"),
    ("", "[profile.dev]", "[profile.dev]"),
    ("", "[profile]", "[profile]"),
    ("", "[profile.legacy]", "[profile.legacy]"),
    ("", "[build.debug]", "[build.debug]"),
    ("", "[project]", "[project]"),
    ("[build]\n", "platform=\"linux-x64\"", "linux-x64"),
    ("[build]\n", "gc=\"required\"", "required"),
    ("[build]\n", "gc=\"\"", "\""),
    ("[build]\n", "gc='auto'", "'auto'"),
    ("[build]\n", "gc=\"auto\" extra", "extra"),
    ("[build]\n", "jobs=\"2\"", "jobs"),
    ("[build]\n", "profile=\"dev\"", "profile"),
    ("[build]\n", "optimize=\"speed\"", "optimize"),
    ("[build]\ngc=\"forbid\"\n", "gc=\"auto\"", "gc"),
    (
        "[build]\nplatform=\"windows-x64\"\n",
        "platform=\"windows-x64\"",
        "platform",
    ),
    ("[build]\ngc=\"auto\"\n", "[build]", "[build]"),
    ("[profile.dev]\n", "debug=\"lines\"", "debug"),
    ("[profile.release]\n", "gc=\"auto\"", "gc"),
    ("[profile.release]\n", "optimize=\"legacy\"", "legacy"),
    ("[profile.dev]\n", "optimize=\"Speed\"", "Speed"),
    (
        "[profile.dev]\noptimize=\"speed\"\n",
        "optimize=\"speed\"",
        "optimize",
    ),
    (
        "[profile.release]\noptimize=\"size\"\n",
        "[profile.release]",
        "[profile.release]",
    ),
];

const BAD_FLAGS: &[(&str, &str, &str, &str)] = &[
    ("windows-x86", "dev", "", "--platform"),
    ("", "legacy", "", "--profile"),
    ("", "size", "", "--profile"),
    ("", "release", "legacy", "--optimize"),
    ("", "", "O2", "--optimize"),
];

fn optional(s: &str) -> Option<&str> {
    (!s.is_empty()).then_some(s)
}

#[test]
fn selected_profile_and_gc_limits() {
    for &(suffix, profile, optimize, no_gc, expected) in CASES {
        let options = match suffix {
            None => BuildOptions::default(),
            Some(extra) => {
                let m = parse_manifest("lite.toml", format!("{OLD}{extra}").as_bytes()).unwrap();
                assert_eq!(m.source, "lib/src");
                assert_eq!(m.targets["app"], "cmd.app");
                assert_eq!(m.targets["z"], "cmd.z");
                m.build
            }
        };
        let config = options
            .resolve(None, optional(profile), optional(optimize), no_gc)
            .unwrap();
        assert_eq!(config.platform, "windows-x64");
        assert_eq!(
            format!("{} {} {}", config.profile, config.optimize, config.no_gc),
            expected
        );
    }
}

#[test]
fn reject_malformed_and_unused_configuration_at_original_bytes() {
    for &(before, line, _) in BAD {
        let input = format!("{OLD}{before}{line}\r\n");
        let err = parse_manifest("lite.toml", input.as_bytes()).unwrap_err();
        let site = Snapshot::manifest_location(&err).unwrap();
        assert_eq!(site["file"], "lite.toml");
        assert_eq!(site["start"], OLD.len() + before.len(), "{err}");
        assert_eq!(site["end"], input.len() - 2, "{err}");
    }
    let mut input = format!("{OLD}{FULL} # ").into_bytes();
    input.extend_from_slice(&[0xf0, 0x9f]);
    let err = parse_manifest("lite.toml", &input).unwrap_err();
    let site = Snapshot::manifest_location(&err).unwrap();
    assert_eq!(site["start"], input.len() - 2);
    assert_eq!(site["end"], input.len());
}

#[test]
fn cli_values_are_validated_even_with_a_project_default() {
    let m = parse_manifest("lite.toml", format!("{OLD}{FULL}").as_bytes()).unwrap();
    for &(machine, profile, optimize, _) in BAD_FLAGS {
        assert!(
            m.build
                .resolve(
                    optional(machine),
                    optional(profile),
                    optional(optimize),
                    false
                )
                .is_err()
        );
    }
    assert!(m.build.resolve(Some(""), None, None, false).is_err());
    assert!(m.build.resolve(None, Some(""), None, false).is_err());
    assert!(m.build.resolve(None, None, Some(""), false).is_err());
    assert!(
        m.build
            .resolve(Some("windows-x64"), None, None, false)
            .unwrap()
            .no_gc
    );
}

fn directory(name: &str) -> PathBuf {
    let base = PathBuf::from("target/v06/manifest");
    fs::create_dir_all(&base).unwrap();
    let mut attempt = 0;
    loop {
        let root = base.join(format!("{name}-{}-{attempt}", std::process::id()));
        match fs::create_dir(&root) {
            Ok(()) => return root.canonicalize().unwrap(),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => attempt += 1,
            Err(e) => panic!("{e}"),
        }
    }
}

#[test]
fn snapshot_uses_its_own_bytes_and_file_mode_ignores_neighbors() {
    let root = directory("snapshot");
    let manifest = root.join("lite.toml");
    let main = root.join("lib/src/cmd/app/main.lite");
    fs::create_dir_all(main.parent().unwrap()).unwrap();
    fs::write(&main, "int Main() { return 42; }").unwrap();
    fs::write(&manifest, format!("{OLD}{FULL}")).unwrap();
    let mut req = Request {
        project: true,
        entry: manifest.to_str().unwrap().into(),
        target: Some("app".into()),
        ..Request::default()
    };
    let first = snapshot(&req, &Overlay::new()).unwrap();
    req.all = true;
    assert!(
        snapshot(&req, &Overlay::new())
            .unwrap_err()
            .contains("--all-targets")
    );
    req.all = false;
    fs::write(&manifest, format!("{OLD}{AUTO}")).unwrap();
    let next = snapshot(&req, &Overlay::new()).unwrap();
    assert_ne!(first.fingerprint, next.fingerprint);
    assert_eq!(first.build_options().unwrap().gc.as_deref(), Some("forbid"));
    assert_eq!(next.build_options().unwrap().gc.as_deref(), Some("auto"));
    fs::write(root.join("main.lite"), "int Main() { return 42; }").unwrap();
    fs::write(&manifest, "broken").unwrap();
    let file = Request {
        entry: root.join("main.lite").to_str().unwrap().into(),
        ..Request::default()
    };
    assert_eq!(
        snapshot(&file, &Overlay::new())
            .unwrap()
            .build_options()
            .unwrap(),
        BuildOptions::default()
    );
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn legacy_and_configured_builds_reject_gc_before_tool_discovery() {
    let root = directory("forbid");
    let app = root.join("lib/src/cmd/app");
    fs::create_dir_all(&app).unwrap();
    fs::write(
        app.join("main.lite"),
        include_str!("../examples/cycle.lite"),
    )
    .unwrap();
    let manifest = root.join("lite.toml");
    let run = |flags: &[&str], code: i32| {
        let output = std::process::Command::new(env!("CARGO_BIN_EXE_lite"))
            .current_dir(&root)
            .env("LITE_TOOLCHAIN", root.join("missing"))
            .args([
                "build",
                "--project",
                "lite.toml",
                "--target",
                "app",
                "--json",
            ])
            .args(flags)
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(code), "{output:?}");
        serde_json::from_slice::<serde_json::Value>(&output.stdout).unwrap()
    };
    let plan = ["--profile", "release", "--plan", "--json-version", "2"];
    fs::write(&manifest, format!("{OLD}{FULL}")).unwrap();
    let legacy = run(&[], 1);
    assert_eq!(legacy["version"], 1);
    assert_eq!(legacy["diagnostics"][0]["code"], "E0501");
    let configured = run(&plan, 1);
    assert_eq!(configured["version"], 2);
    assert_eq!(configured["diagnostics"][0]["code"], "E0501");
    assert_eq!(configured["configuration"]["no_gc"], true);
    assert_eq!(configured["configuration"]["optimize"], "size");

    let bad = "gc=\"sometimes\"";
    let prefix = format!("{OLD}[build]\r\n");
    fs::write(&manifest, format!("{prefix}{bad}\r\n")).unwrap();
    for flags in [&[][..], &plan[..]] {
        let report = run(flags, 2);
        let site = &report["diagnostics"][0]["primary"];
        assert_eq!(site["file"], "lite.toml");
        assert_eq!(site["start"], prefix.len());
        assert_eq!(site["end"], prefix.len() + bad.len());
    }
    assert!(!root.join(".lite").exists());
    fs::remove_dir_all(root).unwrap();
}
