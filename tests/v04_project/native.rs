use super::*;
use platform::{ARGS, FILES, HEAP, PROVIDERS, effects};
use std::ffi::{OsString, c_void};
use std::io::{BufRead, BufReader};
use std::os::windows::{ffi::OsStringExt, fs::OpenOptionsExt, io::AsRawHandle};
use std::path::Path;

impl Case {
    fn compile(&self, text: &str, gc: bool, objects: &[&str]) -> Value {
        let flags = if gc {
            &["--test-runtime"][..]
        } else {
            &["--test-runtime", "--no-gc"][..]
        };
        let report = self.file("build", text, flags, 0);
        assert_eq!(report["requires_gc"], gc);
        assert_eq!(report["output"], "main.exe");
        artifacts(&self.cwd.join(".lite/main"), &report, objects);
        report
    }

    fn build_target(&self, target: &str) -> PathBuf {
        let report = self.project("build", &["--target", target, "--no-gc"], 0);
        let dir = self.dir.join(".lite").join(target);
        let exe = dir.join(format!("{target}.exe"));
        let output = self.cwd.join(report["output"].as_str().unwrap());
        assert_eq!(
            fs::canonicalize(output).unwrap(),
            fs::canonicalize(&exe).unwrap()
        );
        artifacts(&dir, &report, &[]);
        exe
    }

    fn program(&self) -> Command {
        let mut cmd = Command::new(self.cwd.join("main.exe"));
        cmd.env_remove("LITE_TEST_COPIES")
            .env_remove("LITE_TEST_LIST");
        cmd
    }

    #[track_caller]
    fn probe(&self, args: &[&str], code: i32) -> Vec<u8> {
        let (out, err) = self.run(self.program().args(args), code);
        balanced(&err);
        out
    }
}

fn balanced(log: &str) {
    assert!(
        log.lines()
            .any(|line| line.starts_with("lite:alloc calls=") && line.ends_with(" live=0")),
        "{log}"
    );
}

fn artifacts(dir: &Path, report: &Value, objects: &[&str]) {
    let map =
        String::from_utf8_lossy(&fs::read(dir.join("program.map")).unwrap()).to_ascii_lowercase();
    let ir = fs::read_to_string(dir.join("program.ll")).unwrap();
    let instances: Value =
        serde_json::from_slice(&fs::read(dir.join("instances.json")).unwrap()).unwrap();
    assert_eq!(instances, report["instances"]);
    for object in ["program", "core", "list", "table", "args", "fs", "io", "gc"] {
        let name = format!("{object}.obj");
        let present = matches!(object, "program" | "core") || objects.contains(&object);
        assert_eq!(dir.join(&name).is_file(), present, "{dir:?}/{name}");
        assert_eq!(
            map.split_whitespace().any(|s| s == name),
            present,
            "{dir:?} link {name}"
        );
    }
    if !objects.contains(&"gc") {
        assert!(!ir.contains("@lite_gc_") && !ir.contains("%Root"));
        assert!(!map.contains("lite_gc_"));
    }
}

#[test]
#[ignore = "requires LLVM and MSVC"]
fn a03_shared_module_and_same_basename_targets_keep_distinct_products() {
    let case = modules::split();
    let app = case.build_target("app");
    let bytes = fs::read(&app).unwrap();
    let other = case.build_target("other");
    assert_eq!(fs::read(&app).unwrap(), bytes);
    for (exe, status) in [(app, 42), (other, 43)] {
        let (out, err) = case.run(&mut Command::new(exe), status);
        assert!(out.is_empty() && err.is_empty());
    }
    let case = modules::diamond();
    let app = case.build_target("app");
    case.run(&mut Command::new(app), 42);
    let data = fs::read(case.dir.join(".lite/app/instances.json")).unwrap();
    let v: Value = serde_json::from_slice(&data).unwrap();
    assert_eq!(
        array(&v)
            .iter()
            .filter(|i| i["declaration"] == "base.Id")
            .count(),
        1,
        "{v}"
    );
}

#[test]
#[ignore = "requires LLVM and MSVC"]
fn a07_nested_independent_owners_drop_on_every_back_edge() {
    let case = Case::new(ANSWER);
    case.compile(scope::OWNERS, false, &[]);
    assert!(case.probe(&[], 42).is_empty());
}

#[test]
#[ignore = "requires LLVM and MSVC"]
fn a10_exact_wide_arguments_and_invalid_utf16_before_entry() {
    let case = Case::new(ANSWER);
    case.compile(ARGS, false, &["args", "list", "io"]);
    assert_eq!(case.probe(&[], 42), b"count 0\n");
    let args = [
        "",
        " ",
        "a b",
        "\"quoted\"",
        "a\\\"b",
        "tail \\",
        "\\\\",
        "-q",
        "--",
        "组合 🦀",
        "",
    ];
    let mut expected = format!("count {}\n", args.len());
    for s in args {
        expected.push_str(&format!("{} {s}\n", s.len()));
    }
    assert_eq!(case.probe(&args, 42), expected.as_bytes());
    let malformed = OsString::from_wide(&[0xd800]);
    let (out, err) = case.run(case.program().arg("private-sentinel").arg(malformed), 2);
    assert!(
        out.is_empty() && !err.is_empty() && !err.contains("private-sentinel"),
        "{err}"
    );
}

fn files() -> Case {
    let case = Case::new(ANSWER);
    case.compile(FILES, false, &["args", "list", "io", "fs"]);
    case
}

#[test]
#[ignore = "requires LLVM and MSVC"]
fn a10_paths_explicit_base_root_and_segment_validation() {
    let case = files();
    for segment in ["", ".", "..", "a/b", r"a\b", r"C:\", r"\abs"] {
        assert_eq!(case.probe(&["join", segment], 2), b"segment\n");
    }
    assert_eq!(case.probe(&["nul", ""], 2), b"segment\n");
    assert_eq!(
        case.probe(&["join", "名 🦀.txt"], 0),
        "名 🦀.txt\n".as_bytes()
    );
    assert_eq!(case.probe(&["base", "child"], 2), b"base\n");
    assert_eq!(case.probe(&["resolve", "C:relative"], 2), b"path\n");
    assert_eq!(case.probe(&["root", r"C:\"], 0), b"C:\\\n");
    let target = case.cwd.join(ROOT).join("名 🦀");
    let expected = format!("{}\n", target.display());
    assert_eq!(
        case.probe(&["resolve", &format!("{ROOT}/dir/../名 🦀")], 0),
        expected.as_bytes()
    );
    assert_eq!(
        case.probe(&["resolve", target.to_str().unwrap()], 0),
        expected.as_bytes()
    );
}

fn bytes_output(bytes: &[u8]) -> Vec<u8> {
    let mut text = format!("count {}\n", bytes.len());
    for b in bytes {
        text.push_str(&format!("{b}\n"));
    }
    text.into_bytes()
}

#[test]
#[ignore = "requires LLVM and MSVC"]
fn a10_utf8_and_bytes_preserve_input_and_enforce_limits() {
    let case = files();
    let file = &format!("{ROOT}/数据 🦀.bin");
    let write = |data: &[u8]| case.write("数据 🦀.bin", data);
    let exact = b"\xef\xbb\xbfA\r\n\x00\x1a";
    for bytes in [&b""[..], b"\xef\xbb\xbf", exact, "字🦀".as_bytes()] {
        write(bytes);
        let limit = if bytes.is_empty() { "zero" } else { "eight" };
        assert_eq!(
            case.probe(&["utf8", file, limit], 0),
            [bytes, b"\n"].concat()
        );
        assert_eq!(case.probe(&["bytes", file, limit], 0), bytes_output(bytes));
    }
    for (input, expected) in [
        (&b"A\xffB\xff"[..], "invalid 1 2 4\n"),
        (b"\xef\xbb\xbf\r\n\xe2\x82", "invalid 5 7 7\n"),
        (b"a\xf0\x9f\x92Xabc", "invalid 1 4 8\n"),
        (b"\xed\xa0\x80", "invalid 0 1 3\n"),
        (b"\xc0\x80", "invalid 0 1 2\n"),
    ] {
        write(input);
        assert_eq!(case.probe(&["utf8", file, "eight"], 1), expected.as_bytes());
        assert_eq!(
            case.probe(&["bytes", file, "eight"], 0),
            bytes_output(input)
        );
    }
    for mode in ["bytes", "utf8"] {
        write(b"1");
        assert_eq!(case.probe(&[mode, file, "negative"], 1), b"limit -7\n");
        assert_eq!(case.probe(&[mode, file, "zero"], 1), b"large 0\n");
        write(b"123456789");
        assert_eq!(case.probe(&[mode, file, "eight"], 1), b"large 8\n");
    }
    let mut split = vec![b'x'; 65535];
    split.extend_from_slice("🦀".as_bytes());
    write(&split);
    split.push(b'\n');
    assert_eq!(case.probe(&["utf8", file, "large"], 0), split);
    split[65536] = 0xff;
    write(&split);
    assert_eq!(
        case.probe(&["utf8", file, "large"], 1),
        b"invalid 65535 65536 65540\n"
    );
}

#[test]
#[ignore = "requires LLVM and MSVC"]
fn a10_directory_kinds_and_io_failures_are_not_empty_successes() {
    let case = files();
    case.write("data/名 🦀.lite", "abc");
    fs::create_dir(case.dir.join("data/dir")).unwrap();
    modules::junction(&case.dir, r"data\alias", "src");
    let dir = format!("{ROOT}/data");
    let file = format!("{dir}/名 🦀.lite");
    let output = String::from_utf8(case.probe(&["dir", &dir, ""], 0)).unwrap();
    let mut entries: Vec<_> = output.lines().collect();
    entries.sort_unstable();
    assert_eq!(entries, ["dir dir", "file 名 🦀.lite", "link alias"]);
    let identity = |name: &str| case.probe(&["identity", name, ""], 0);
    assert_eq!(identity(&format!("{dir}/alias")), b"link\n");
    let id = identity(&file);
    assert!(id.len() > 1 && id != b"link\n");
    case.write("copy.lite", "abc");
    fs::hard_link(case.cwd.join(&file), case.dir.join("same.lite")).unwrap();
    assert_eq!(identity(&format!("{ROOT}/same.lite")), id);
    assert_ne!(identity(&format!("{ROOT}/copy.lite")), id);
    assert!(
        case.probe(&["dir", &format!("{dir}/dir"), ""], 0)
            .is_empty()
    );
    assert_eq!(case.probe(&["dir", &file, ""], 1), b"kind 267\n");
    for mode in ["dir", "bytes", "utf8"] {
        assert_eq!(
            case.probe(&[mode, &format!("{dir}/missing"), ""], 1),
            b"missing 2\n"
        );
    }
    // NTFS permits an unpaired surrogate. An enumeration must fail without
    // returning any entries, including the valid names read before it.
    let bad = OsString::from_wide(&[b'z' as u16, 0xd800]);
    fs::write(case.dir.join("data").join(bad), b"").unwrap();
    assert_eq!(case.probe(&["dir", &dir, ""], 1), b"name\n");
    let _exclusive = fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(case.cwd.join(&file))
        .unwrap();
    for mode in ["bytes", "utf8"] {
        assert_eq!(case.probe(&[mode, &dir, ""], 1), b"kind 267\n");
        assert_eq!(case.probe(&[mode, &file, ""], 1), b"denied 32\n");
    }
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn LockFile(file: *mut c_void, low: u32, high: u32, size: u32, size_high: u32) -> i32;
    fn GetProcessHandleCount(process: *mut c_void, count: *mut u32) -> i32;
}

#[test]
#[ignore = "requires LLVM, MSVC and Windows byte-range locks"]
fn a10_read_fault_after_a_full_chunk_never_delivers_a_prefix() {
    let case = files();
    case.write("fault.bin", vec![b'x'; 131072]);
    let file = fs::File::open(case.dir.join("fault.bin")).unwrap();
    // SAFETY: file owns a live synchronous handle until both children exit.
    let locked = unsafe { LockFile(file.as_raw_handle(), 65536, 0, 1, 0) };
    assert_ne!(locked, 0, "{}", std::io::Error::last_os_error());
    for mode in ["bytes", "utf8"] {
        assert_eq!(
            case.probe(&[mode, &format!("{ROOT}/fault.bin"), "large"], 1),
            b"denied 33\n"
        );
    }
}

fn handles(case: &Case, count: &str) -> u32 {
    let mut child = case
        .program()
        .current_dir(&case.cwd)
        .args(["probe", &format!("{ROOT}/data/value"), count])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    // Read the count while the child is alive and blocked on stdin. Process
    // teardown would close leaked handles and conceal the failure.
    let out = child.stdout.take().unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    let reader = std::thread::spawn(move || {
        let mut line = String::new();
        BufReader::new(out).read_line(&mut line).unwrap();
        let _ = tx.send(line);
    });
    let line = rx.recv_timeout(Duration::from_secs(30));
    let mut count = 0;
    // SAFETY: Child owns the process handle and count points to writable u32.
    let ok = unsafe { GetProcessHandleCount(child.as_raw_handle(), &mut count) };
    if line.is_err() {
        let _ = child.kill();
    }
    let result = child.wait_with_output().unwrap();
    reader.join().unwrap();
    assert_eq!(line.unwrap(), "ready\n", "{result:?}");
    assert!(result.status.success(), "{result:?}");
    balanced(std::str::from_utf8(&result.stderr).unwrap());
    assert_ne!(ok, 0);
    count
}

#[test]
#[ignore = "requires LLVM and MSVC"]
fn a10_repeated_read_and_enumeration_release_handles_before_exit() {
    let case = files();
    case.write("data/value", "abc");
    let few = handles(&case, "eight");
    let many = handles(&case, "repeat");
    assert!(
        many <= few + 3,
        "8 iterations: {few}, 128 iterations: {many}"
    );
}

#[test]
#[ignore = "requires LLVM and MSVC"]
fn a11_concrete_provider_selects_instance_and_link_objects() {
    let case = Case::new(ANSWER);
    let disk = PROVIDERS.replace("return FromMemory();", "return FromDisk();");
    let data = case.cwd.join("源 文件.txt");
    for (text, ty, objects, tags) in [
        (
            disk.as_str(),
            "Disk",
            &["fs", "list"][..],
            &["fs.list", "fs.read"][..],
        ),
        (PROVIDERS, "Memory", &[][..], &[][..]),
    ] {
        let report = case.compile(text, false, objects);
        effects(&report, tags);
        let loads: Vec<_> = array(&report["instances"])
            .iter()
            .filter(|i| i["declaration"] == "Load")
            .collect();
        assert_eq!(loads.len(), 1, "{report}");
        assert_eq!(loads[0]["type_arguments"], json!([ty]));
        effects(loads[0], tags);
        assert_eq!(loads[0]["requires_gc"], false);
        fs::write(&data, "甲42").unwrap();
        assert!(case.probe(&[], 42).is_empty());
        fs::write(&data, "乙42").unwrap();
        assert!(
            case.probe(&[], if ty == "Disk" { 1 } else { 42 })
                .is_empty()
        );
    }
    let both = PROVIDERS.replace(
        "return FromMemory();",
        "if (FromDisk() == FromMemory()) { return 42; } return 1;",
    );
    let report = case.compile(&both, false, &["fs", "list"]);
    let loads: Vec<_> = array(&report["instances"])
        .iter()
        .filter(|i| i["declaration"] == "Load")
        .collect();
    assert_eq!(loads.len(), 2, "{report}");
    assert_ne!(loads[0]["symbol"], loads[1]["symbol"]);
    for (ty, tags) in [("Disk", &["fs.list", "fs.read"][..]), ("Memory", &[][..])] {
        effects(
            loads
                .iter()
                .find(|i| i["type_arguments"] == json!([ty]))
                .unwrap(),
            tags,
        );
    }
    assert!(case.probe(&[], 1).is_empty());
    fs::write(&data, "甲42").unwrap();
    assert!(case.probe(&[], 42).is_empty());
}

#[test]
#[ignore = "requires LLVM and MSVC"]
fn a11_no_argument_computation_and_legacy_shared_cycle() {
    let case = Case::new(ANSWER);
    case.compile(ANSWER, false, &[]);
    assert!(case.probe(&[], 42).is_empty());
    cycle(&case, include_str!("../../examples/cycle.lite"), 0);
}

#[test]
#[ignore = "requires LLVM and MSVC"]
fn a11_interface_instance_collects_shared_cycle() {
    cycle(&Case::new(ANSWER), HEAP, 42);
}

fn cycle(case: &Case, text: &str, status: i32) {
    case.compile(text, true, &["gc"]);
    let (out, log) = case.run(&mut case.program(), status);
    assert!(
        out.is_empty() && log.contains("lite:gc live=2") && log.contains("lite:gc live=0"),
        "{log}"
    );
    balanced(&log);
}
