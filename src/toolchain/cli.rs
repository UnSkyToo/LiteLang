use super::*;
use std::process::ExitCode;

pub fn run(args: &[String], json: bool) -> Result<ExitCode, String> {
    match command(args, json) {
        Ok(document) => {
            if json {
                println!("{document}")
            } else {
                println!("{document:#}")
            }
            Ok(ExitCode::SUCCESS)
        }
        Err(message) if json => {
            println!(
                "{}",
                json!({"version":2,"ok":false,"status":"error",
                "diagnostics":[{"code":"E9001","message":message,"severity":"error",
                "primary":lite::workspace::Snapshot::manifest_location(&message),"related":[]}]})
            );
            Ok(ExitCode::from(2))
        }
        Err(message) => Err(message),
    }
}

fn command(args: &[String], json: bool) -> Result<Value, String> {
    let mut args = args.iter().map(String::as_str);
    let action = args.next().ok_or("toolchain 需要 show 或 lock")?;
    if !matches!(action, "show" | "lock") {
        return Err("toolchain 需要 show 或 lock".into());
    }
    let mut flags = BTreeMap::new();
    while let Some(key) = args.next() {
        let value = match key {
            "--json" => "",
            "--project" | "--linker" | "--json-version" | "--cursor" | "--max-bytes" => args
                .next()
                .filter(|v| !v.is_empty() && !v.starts_with("--"))
                .ok_or_else(|| format!("{key} 缺少参数"))?,
            _ => return Err(format!("toolchain 未知选项 {key}")),
        };
        if flags.insert(key, value).is_some() {
            return Err(format!("toolchain 选项重复 {key}"));
        }
    }
    if flags
        .get("--json-version")
        .is_some_and(|v| *v != "2" || !json)
    {
        return Err("toolchain 只支持 --json --json-version 2".into());
    }
    if (flags.contains_key("--max-bytes") || flags.contains_key("--cursor"))
        && (!json || action != "show")
    {
        return Err("分页参数仅用于 toolchain show --json".into());
    }
    let (root, build) = if let Some(&file) = flags.get("--project") {
        let path = std::path::absolute(file).map_err(|e| e.to_string())?;
        if path
            .file_name()
            .and_then(|s| s.to_str())
            .is_none_or(|n| n.eq_ignore_ascii_case(lock::FILE))
        {
            return Err("--project 需要清单文件".into());
        }
        let input = fs::read(&path).map_err(|e| format!("无法读取清单 {file}，{e}"))?;
        let manifest = lite::workspace::parse_manifest(file, &input)?;
        (
            path.parent().ok_or("无法定位工程目录")?.to_owned(),
            manifest.build,
        )
    } else {
        (
            env::current_dir().map_err(|e| e.to_string())?,
            Default::default(),
        )
    };

    // Lock once for any profile: include probe and production archives.
    // Building native.exe itself may precede the optional native identity.
    let linker = flags.get("--linker").copied().unwrap_or("msvc");
    let mut tools = resolve(linker, "exe", true, false)?;
    let kit = discover::Kit::new(&tools.inputs.files["seed"].0)?;
    kit.runtime(&mut tools.inputs, "rt_test")?;
    kit.runtime(&mut tools.inputs, "gc_test")?;
    discover::native(&mut tools.inputs)?;
    let text = lock::encode(&tools.inputs.digests);
    let identity = sha256(text.as_bytes())?;
    if action == "lock" {
        lock::publish(&root, &text)?;
        return Ok(
            json!({"version":2,"ok":true,"status":"locked","diagnostics":[],
            "lock":root.join(lock::FILE),"sha256":identity,"linker":linker,
            "seed":tools.seed_id,"native":tools.inputs.digests.get("native")}),
        );
    }
    let mut document = tools.report();
    document["version"] = json!(2);
    document["ok"] = json!(true);
    document["diagnostics"] = json!([]);
    document["status"] = json!("resolved");
    document["sha256"] = json!(identity);
    document["configuration"] = json!({"cpu":"x86-64","gc":build.gc.as_deref().unwrap_or("auto"),
        "dev":build.dev.as_deref().unwrap_or("fast-build"),
        "release":build.release.as_deref().unwrap_or("speed"),
        "profiles":tools.inputs.digests["profiles"]});
    let budget = match flags.get("--max-bytes") {
        Some(v) => v.parse().map_err(|_| "--max-bytes 需要正整数")?,
        None if json => 4096,
        None => usize::MAX,
    };
    page(document, budget, flags.get("--cursor").copied())
}

fn page(mut document: Value, budget: usize, cursor: Option<&str>) -> Result<Value, String> {
    let snapshot = sha256(document.to_string().as_bytes())?;
    let files = document["files"].take();
    // Prefer compiler and tool choices over the longer DLL inventory on
    // the first screen. The underlying JSON map is sorted by key.
    let mut files = files.as_object().unwrap().iter().collect::<Vec<_>>();
    files.sort_by_key(|(k, _)| match k.as_str() {
        "seed" | "native" | "opt" | "llc" | "link" => 0,
        k if k.starts_with("dep.") => 3,
        k if k.starts_with("lib.") => 2,
        _ => 1,
    });
    let start = match cursor {
        None => 0,
        Some(c) => c
            .split_once('.')
            .filter(|(id, _)| *id == snapshot)
            .and_then(|(_, n)| n.parse::<usize>().ok())
            .filter(|n| *n > 0 && *n < files.len())
            .ok_or("工具链游标已过期或无效")?,
    };
    let mut selected = serde_json::Map::new();
    let mut best = None;
    for (i, &(k, v)) in files.iter().enumerate().skip(start) {
        selected.insert(k.clone(), v.clone());
        let next = (i + 1 < files.len()).then(|| format!("{snapshot}.{}", i + 1));
        document["files"] = Value::Object(selected.clone());
        document["page"] =
            json!({"total":files.len(),"start":start,"next":next,"complete":next.is_none()});
        if document.to_string().len() < budget {
            best = Some(document.clone())
        }
    }
    best.ok_or_else(|| "工具链分页预算不足，需容纳至少一项及末尾 LF".into())
}
