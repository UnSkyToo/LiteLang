use super::*;
use std::fs::File;
use std::process::Stdio;
use std::time::{Duration, Instant};

fn run(row: &Value, code: i32) {
    assert_eq!(
        Command::new(row["output"].as_str().unwrap())
            .status()
            .unwrap()
            .code(),
        Some(code)
    );
}

fn stages(row: &Value) -> Value {
    Value::Array(
        row["phases"]
            .as_array()
            .unwrap()
            .iter()
            .map(|p| p["result"].clone())
            .collect(),
    )
}

fn read(v: &Value) -> Vec<u8> {
    fs::read(v.as_str().unwrap()).unwrap()
}

#[test]
#[ignore = "Windows x64 LLVM, MSVC and LLD"]
fn incremental_recomputes_generic_body_and_preserves_order() {
    let p = Project::new("incremental");
    let cold = p.build(&["--jobs", "1", "--timings"], 0);
    let warm = p.build(&["--jobs", "2", "--timings"], 0);
    for i in 0..2 {
        let row = &warm["outputs"][i];
        assert_eq!(row["target"], if i == 0 { "one" } else { "two" });
        assert_eq!(
            stages(&cold["outputs"][i]),
            json!(["rebuilt", "rebuilt", "rebuilt"])
        );
        assert_eq!(stages(row), json!(["hit", "hit", "hit"]));
        assert_eq!(read(&row["output"]), read(&cold["outputs"][i]["output"]));
        run(row, 41 + i as i32);
    }
    let file = p.0.join("src/two/entry.lite");
    let old = file.metadata().unwrap();
    let source = fs::read_to_string(&file)
        .unwrap()
        .replace("return a;", "return b;");
    fs::write(&file, &source).unwrap();
    File::options()
        .write(true)
        .open(&file)
        .unwrap()
        .set_modified(old.modified().unwrap())
        .unwrap();
    assert_eq!(old.len(), file.metadata().unwrap().len());
    assert_eq!(
        old.modified().unwrap(),
        file.metadata().unwrap().modified().unwrap()
    );
    let edit = p.build(&["--why"], 0);
    assert_eq!(stages(&edit["outputs"][0]), json!(["hit", "hit", "hit"]));
    let changed = &edit["outputs"][1];
    assert_eq!(
        changed["phases"][0]["changed"],
        json!(["src/two/entry.lite"])
    );
    assert_eq!(stages(changed), json!(["rebuilt", "rebuilt", "rebuilt"]));
    run(changed, 43);
    let extra = p.0.join("src/two/extra.lite");
    fs::write(&extra, "// no effect\n").unwrap();
    let added = p.build(&[], 0);
    assert_eq!(
        stages(&added["outputs"][1]),
        json!(["rebuilt", "hit", "hit"])
    );
    fs::remove_file(extra).unwrap();
    let lld = p.build(&["--linker", "lld"], 0);
    for row in lld["outputs"].as_array().unwrap() {
        assert_eq!(stages(row), json!(["hit", "hit", "rebuilt"]));
    }
    run(&lld["outputs"][1], 43);
    let prev = read(&edit["manifest"]);
    p.put("src/two/entry.lite", "int Main() { return unknown; }\n");
    assert_eq!(p.build(&[], 1)["publication"], "not_published");
    assert_eq!(read(&edit["manifest"]), prev);
}

#[test]
#[ignore = "Windows x64 LLVM and MSVC"]
fn corrupt_blob_bad_index_capacity_and_no_cache() {
    let p = Project::new("corrupt");
    let cache = p.0.join(".lite/seed/cache");
    let baseline = p.build(&["--no-cache"], 0);
    assert!(!cache.exists());
    assert_eq!(baseline["cache"]["enabled"], false);
    let cold = p.build(&["--why"], 0);
    let phases = &cold["outputs"][0]["phases"];
    let id = phases[1]["files"]["program.obj"]["id"].as_str().unwrap();
    let blob = cache.join(format!("{id}.blob"));
    let mut data = fs::read(&blob).unwrap();
    data[0] ^= 1;
    fs::write(&blob, &data).unwrap();
    let idx = cache.join(format!("{}.json", phases[2]["key"].as_str().unwrap()));
    fs::write(&idx, b"{}").unwrap();
    p.build(&["--no-cache"], 0);
    assert_eq!(fs::read(&blob).unwrap(), data);
    assert_eq!(fs::read(&idx).unwrap(), b"{}");
    let repaired = p.build(&[], 0);
    let row = &repaired["outputs"][0];
    assert_eq!(row["phases"][1]["reason"], "invalid_blob");
    assert_eq!(row["phases"][2]["reason"], "invalid_index");
    run(row, 41);
    let trim = p.build(&["--cache-bytes", "1"], 0);
    assert_eq!(trim["cache"]["bytes"], 0);
    assert_eq!(trim["cache"]["entries"], 0);
    for entry in fs::read_dir(cache).unwrap() {
        assert_eq!(entry.unwrap().path().extension().unwrap(), "lock");
    }
    run(&cold["outputs"][1], 42);
}

fn open_lock(path: &Path) -> File {
    File::options().read(true).write(true).open(path).unwrap()
}

fn wait_for(condition: impl Fn() -> bool) {
    let start = Instant::now();
    while !condition() {
        assert!(
            start.elapsed() < Duration::from_secs(60),
            "worker did not reach the expected lock"
        );
        std::thread::sleep(Duration::from_millis(15));
    }
}

fn contended(file: &File) -> bool {
    match file.try_lock() {
        Ok(()) => {
            file.unlock().unwrap();
            false
        }
        Err(fs::TryLockError::WouldBlock) => true,
        Err(e) => panic!("{e}"),
    }
}

fn pending(p: &Project) -> std::process::Child {
    p.all()
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap()
}

#[test]
#[ignore = "Windows x64 LLVM and MSVC"]
fn cancelled_waiter_dead_producer_and_retry() {
    let p = Project::new("queues");
    let cold = p.build(&["--cache-bytes", "0"], 0);
    let cache = p.0.join(".lite/seed/cache");
    let key = cold["outputs"][0]["phases"][0]["key"].as_str().unwrap();
    let stripe = open_lock(&cache.join(format!("producer-{}.lock", &key[..2])));
    let catalog = open_lock(&cache.join("catalog.lock"));
    catalog.lock().unwrap();
    let mut owner = pending(&p);
    wait_for(|| contended(&stripe));
    let mut waiter = pending(&p);
    let in_worker = |pid: u32| {
        let prefix = format!("work-{pid:x}-");
        fs::read_dir(p.0.join(".lite/seed"))
            .unwrap()
            .flatten()
            .any(|e| {
                e.file_name().to_string_lossy().starts_with(&prefix) && e.path().join("t0").is_dir()
            })
    };
    wait_for(|| in_worker(waiter.id()));
    waiter.kill().unwrap();
    waiter.wait().unwrap();
    assert!(contended(&stripe));
    let retry = pending(&p);
    wait_for(|| in_worker(retry.id()));
    owner.kill().unwrap();
    owner.wait().unwrap();
    wait_for(|| contended(&stripe));
    catalog.unlock().unwrap();
    let recovered = parse(retry.wait_with_output().unwrap(), 0);
    assert_eq!(recovered["outputs"][0]["phases"][0]["waited"], true);
    run(&recovered["outputs"][0], 41);
    assert_eq!(
        stages(&p.build(&[], 0)["outputs"][0]),
        json!(["hit", "hit", "hit"])
    );
}

#[test]
#[ignore = "Windows x64 LLVM and MSVC"]
fn old_task_cannot_publish_and_failed_write_keeps_the_whole_group() {
    use std::os::windows::fs::OpenOptionsExt;
    let p = Project::new("publish");
    let first = p.build(&[], 0);
    let cache = p.0.join(".lite/seed/cache");
    let key = first["outputs"][0]["phases"][0]["key"].as_str().unwrap();
    let stripe = open_lock(&cache.join(format!("producer-{}.lock", &key[..2])));
    let catalog = open_lock(&cache.join("catalog.lock"));
    catalog.lock().unwrap();
    let old = pending(&p);
    wait_for(|| contended(&stripe));
    // Even identical source and output bytes cannot authorize an old
    // request to replace a generation that was not there when it began.
    let new = p.build(&["--no-cache"], 0);
    let pointer = Path::new(new["manifest"].as_str().unwrap());
    let before = fs::read(pointer).unwrap();
    catalog.unlock().unwrap();
    let stale = parse(old.wait_with_output().unwrap(), 2);
    assert_eq!(stale["publication"], "superseded");
    assert_eq!(fs::read(pointer).unwrap(), before);

    // Hold the old pointer open without FILE_SHARE_DELETE. Only the
    // final rename fails, after both complete candidates have been built.
    let pin = File::options()
        .read(true)
        .share_mode(1)
        .open(pointer)
        .unwrap();
    let failure = p.build(&[], 2);
    assert_eq!(failure["publication"], "not_published");
    assert_eq!(fs::read(pointer).unwrap(), before);
    drop(pin);
    catalog.lock().unwrap();
    let blocked = pending(&p);
    wait_for(|| contended(&stripe));
    let prefix = format!("{:x}-", blocked.id());
    let candidate = fs::read_dir(pointer.parent().unwrap())
        .unwrap()
        .flatten()
        .find(|e| e.file_name().to_string_lossy().starts_with(&prefix))
        .unwrap()
        .path();
    fs::create_dir(candidate.join("t1/instances.json")).unwrap();
    catalog.unlock().unwrap();
    let failed = parse(blocked.wait_with_output().unwrap(), 2);
    assert_eq!(failed["outputs"][0]["ok"], true);
    assert_eq!(failed["outputs"][1]["ok"], false);
    assert_eq!(failed["publication"], "not_published");
    assert_eq!(fs::read(pointer).unwrap(), before);
    run(&new["outputs"][0], 41);
    run(&new["outputs"][1], 42);

    // A path alias must not give a second entry control over the pointer.
    let alias = p.0.join("other.json");
    fs::hard_link(pointer, &alias).unwrap();
    assert_eq!(p.build(&[], 2)["publication"], "not_published");
    assert_eq!(fs::read(&alias).unwrap(), before);
    fs::remove_file(alias).unwrap();

    catalog.lock().unwrap();
    let again = pending(&p);
    wait_for(|| contended(&stripe));
    let prefix = format!("work-{:x}-", again.id());
    let work = fs::read_dir(p.0.join(".lite/seed"))
        .unwrap()
        .flatten()
        .find(|e| e.file_name().to_string_lossy().starts_with(&prefix))
        .unwrap()
        .path();
    let unknown = work.join("leave-me");
    fs::write(&unknown, "external").unwrap();
    catalog.unlock().unwrap();
    let committed = parse(again.wait_with_output().unwrap(), 0);
    assert_eq!(committed["publication"], "published");
    assert_ne!(committed["cleanup"], "clean");
    let current: Value = serde_json::from_slice(&fs::read(pointer).unwrap()).unwrap();
    assert_eq!(current["generation"], committed["generation"]);
    assert_eq!(fs::read(&unknown).unwrap(), b"external");
}

#[test]
#[ignore = "Windows x64 LLVM and MSVC"]
fn locked_emissions_and_two_independent_uncached_rebuilds() {
    let mut results = Vec::new();
    for (name, jobs) in [("复现 甲", "1"), ("repeat", "2")] {
        let p = Project::new(name);
        let args = [
            "--locked",
            "--no-cache",
            "--reproducible",
            "--debug",
            "lines",
            "--jobs",
            jobs,
        ];
        assert_eq!(p.build(&args, 2)["publication"], "not_published");
        assert!(!p.0.join("lite.toolchain.lock").exists());
        parse(
            Command::new(env!("CARGO_BIN_EXE_lite"))
                .current_dir(&p.0)
                .args(["toolchain", "lock", "--project", "lite.toml", "--json"])
                .output()
                .unwrap(),
            0,
        );
        let v = p.build(&args, 0);
        assert!(!p.0.join(".lite/seed/cache").exists());
        let row = &v["outputs"][0];
        assert!(
            row["phases"]
                .as_array()
                .unwrap()
                .iter()
                .all(|s| s["reason"] == "disabled")
        );
        assert!(!read(&row["artifacts"]["pdb"]).is_empty());
        results.push(["ir", "object", "exe"].map(|kind| read(&row["artifacts"][kind])));
        for (emit, kind) in [("llvm-ir", "ir"), ("obj", "object")] {
            let only = p.build(&["--emit", emit, "--locked"], 0);
            let row = &only["outputs"][0];
            assert_eq!(row["artifacts"].as_object().unwrap().len(), 1);
            assert_eq!(row["output"], row["artifacts"][kind]);
            assert!(!read(&row["output"]).is_empty());
        }
        let lock = p.0.join("lite.toolchain.lock");
        let body = fs::read_to_string(&lock).unwrap();
        fs::write(&lock, body.replace("abi=lite-win64-6", "abi=lite-win64-5")).unwrap();
        assert_eq!(p.build(&args, 2)["publication"], "not_published");
    }
    for (i, kind) in ["ir", "object", "exe"].iter().enumerate() {
        let left = &results[0][i];
        let right = &results[1][i];
        if left != right {
            let offset = left
                .iter()
                .zip(right)
                .position(|(a, b)| a != b)
                .unwrap_or(left.len().min(right.len()));
            panic!("{kind} differs at {offset}");
        }
    }
}
