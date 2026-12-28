use crate::{fix, impact, native, rename};
use lite::{
    analysis::{self, Analysis, Query},
    report,
    workspace::{Overlay, Request},
};
use serde_json::{Value, json};
use std::process::ExitCode;

pub fn run(kind: &str, args: &[String], as_json: bool) -> Result<ExitCode, String> {
    let mut request = Request {
        api: kind == "api",
        ..Default::default()
    };
    let mut q = Query {
        kind: kind.to_owned(),
        ..Default::default()
    };
    let mut probe = false;
    let mut seen = std::collections::BTreeSet::new();
    let mut iter = args.iter();
    let control = matches!(kind, "check" | "build" | "api" | "fix");
    while let Some(arg) = iter.next() {
        if arg.starts_with('-') && !seen.insert(arg) {
            return Err(format!("重复参数 {arg}"));
        }
        let mut next = || -> Result<String, String> {
            iter.next()
                .filter(|s| !s.is_empty() && !s.starts_with("--"))
                .cloned()
                .ok_or_else(|| format!("{arg} 缺少值"))
        };
        match arg.as_str() {
            "--project" if request.entry.is_empty() => {
                request.project = true;
                request.entry = next()?;
            }
            "--target" => request.target = Some(next()?),
            "--all-targets" => request.all = true,
            "--json" => (),
            "--no-gc" => request.no_gc = true,
            "--test-runtime" if kind == "build" => probe = true,
            "--apply" if matches!(kind, "fix" | "rename") => q.apply = true,
            "--plan-id" if kind == "rename" => q.plan_id = Some(next()?),
            "--allow-public" if kind == "rename" => q.allow_public = true,
            "--to" if kind == "rename" => q.to = Some(next()?),
            "--patch" if kind == "impact" => q.patch = Some(next()?),
            "--offset" if !control => {
                q.offset = Some(next()?.parse().map_err(|_| "字节偏移应为非负整数")?)
            }
            "--file" if !control => q.file = Some(next()?.replace('\\', "/")),
            "--symbol" if !control => q.symbol = Some(next()?),
            "--name" if kind == "symbols" => q.name = Some(next()?),
            "--cursor" if !control => q.cursor = Some(next()?),
            "--level" if kind == "context" => q.level = Some(next()?),
            "--intent" if kind == "context" => q.intent = Some(next()?),
            "--max-bytes" if !control => {
                q.max_bytes = Some(next()?.parse().map_err(|_| "字节预算应为非负整数")?)
            }
            name if !name.starts_with('-') && request.entry.is_empty() => {
                request.entry = name.into()
            }
            _ => return Err(format!("无效参数 {arg}")),
        }
    }
    if request.entry.is_empty()
        || (!request.project && (request.all || request.target.is_some()))
        || request.all && (request.target.is_some() || kind == "build")
    {
        return Err("请指定单个文件，或指定清单和有效的目标选择".into());
    }
    if q.symbol.is_some() && (q.offset.is_some() || q.file.is_some()) {
        return Err("--symbol 和位置选择互斥".into());
    }
    let mut a = analysis::analyze(&request, &Overlay::new())?;
    fix::classify(&mut a.diagnostics);
    let (status, result) = match kind {
        "rename" => rename::run(&a, &q)?,
        "impact" => impact::run(&a, &q)?,
        "fix" => fix::project(&a, q.apply)?,
        "check" | "api" | "build" => project(kind, &a, probe)?,
        _ => lite::query::run(&a, &q)?,
    };
    if as_json || q.max_bytes.is_some() {
        println!("{result}");
    } else if matches!(kind, "check" | "build") {
        if status == 0 {
            if let Some(output) = result["output"].as_str() {
                println!("{output}");
            } else {
                println!("{} OK", request.entry);
            }
        } else {
            let sources = a.sources();
            eprint!("{}", report::project_text(&sources, &mut a.diagnostics));
        }
    } else {
        human(&result, 0);
    }
    Ok(ExitCode::from(status))
}

fn human(value: &Value, indent: usize) {
    let pad = "  ".repeat(indent);
    match value {
        Value::Object(values) => {
            if let (Some(path), Some(start), Some(end)) = (
                value["file"].as_str(),
                value["start"].as_u64(),
                value["end"].as_u64(),
            ) {
                println!("{pad}{path} [{start},{end})");
            }
            for (key, v) in values {
                if v.is_object() || v.is_array() {
                    println!("{pad}{key}");
                    human(v, indent + 1)
                } else {
                    println!(
                        "{pad}{key}  {}",
                        v.as_str()
                            .map(str::to_owned)
                            .unwrap_or_else(|| v.to_string())
                    );
                }
            }
        }
        Value::Array(items) => {
            for row in items {
                human(row, indent + 1)
            }
        }
        _ => println!("{pad}{value}"),
    }
}

fn project(kind: &str, a: &Analysis, probe: bool) -> Result<(u8, Value), String> {
    let s = &a.snapshot;
    let mut targets = Vec::new();
    for name in &s.selected {
        let mut obj = a
            .checked
            .get(name)
            .map(report::project_status)
            .unwrap_or_else(|| json!({"ok":false}));
        obj["target"] = json!(name);
        obj["module"] = json!(s.targets[name]);
        targets.push(obj);
    }
    let mut out = json!({"version":1,"ok":a.ok(),"snapshot":s.fingerprint,"targets":targets,
                       "diagnostics":a.diagnostics_json(),"truncated":a.truncated});
    if !a.ok() {
        return Ok((1, out));
    }
    if s.selected.len() == 1 {
        for key in [
            "io",
            "effects",
            "requires_gc",
            "gc_path",
            "conditional_effects",
        ] {
            if let Some(value) = out["targets"][0].get(key).cloned() {
                out[key] = value;
            }
        }
    }
    if kind == "api" {
        let mut modules = std::collections::BTreeMap::new();
        for f in &s.files {
            let Some(target) = f.targets.first() else {
                continue;
            };
            modules.entry(&f.module).or_insert_with(|| {
                let mut obj = report::module_api(&a.checked[target], &f.module);
                obj["targets"] = json!(f.targets);
                obj
            });
        }
        out["modules"] = Value::Array(modules.into_values().collect());
    } else if kind == "build" {
        let target = &s.selected[0];
        let checked = &a.checked[target];
        let gc = checked.deps.requires_gc("Main");
        let io = !checked.deps.io("Main").is_empty();
        let plan = &checked.native;
        let ir = lite::codegen::emit_project(
            &plan.program,
            &plan.facts,
            &plan.reachable,
            &checked.sources,
            probe,
            io,
        )?;
        let dir = s.root.join(".lite").join(target);
        let exe = native::build_target(&dir, target, &ir, gc, probe, io)?;
        let instances = plan.manifest(&checked.sources);
        std::fs::write(dir.join("instances.json"), instances.to_string())
            .map_err(|e| e.to_string())?;
        out["output"] = json!(exe);
        out["instances"] = instances;
    }
    Ok((0, out))
}
