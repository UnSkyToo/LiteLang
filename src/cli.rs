use crate::{fix, impact, native, rename};
use lite::{
    analysis::{self, Analysis, Query},
    report,
    workspace::{Overlay, Request},
};
use serde_json::{Value, json};
use std::{path::Path, process::ExitCode};

mod v2;

pub fn run(kind: &str, args: &[String], as_json: bool) -> Result<ExitCode, String> {
    let new_query = matches!(kind, "type" | "ownership" | "explain")
        || kind == "context" && args.windows(2).any(|p| p == ["--intent", "fix"]);
    let version = args.iter().position(|s| s == "--json-version");
    let as_json = as_json || version.is_some();
    if new_query || version.is_some_and(|i| args.get(i + 1).is_none_or(|v| v != "1")) {
        let result = parse(kind, args, true)
            .map_err(v2::Failure::from)
            .and_then(|(request, q, probe)| v2::execute(request, q, probe));
        let json = as_json || args.iter().any(|s| s == "--max-bytes");
        return match result {
            Ok((status, value)) => {
                if json {
                    println!("{value}");
                } else {
                    human(&value, 0);
                }
                Ok(ExitCode::from(status))
            }
            Err(e) if json => {
                println!("{}", e.report(kind));
                Ok(ExitCode::from(2))
            }
            Err(e) => Err(e.message()),
        };
    }
    let (request, q, probe) = parse(kind, args, false)?;
    // Explicit v1 uses the original file adapters, including fix transactions,
    // library exports and the executable adjacent to the source.
    if !request.project
        && matches!(kind, "check" | "api" | "build" | "fix")
        && let Some(i) = version
    {
        let mut command = vec![kind.to_owned()];
        command.extend_from_slice(&args[..i]);
        command.extend_from_slice(&args[i + 2..]);
        return crate::run(&command, as_json);
    }
    legacy(&request, &q, probe, as_json)
}

fn parse(kind: &str, args: &[String], v2: bool) -> Result<(Request, Query, bool), String> {
    let mut request = Request {
        api: kind == "api",
        ..Default::default()
    };
    let mut q = Query {
        kind: kind.to_owned(),
        json_version: v2.then_some(2),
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
            "--json-version" => match next()?.as_str() {
                "1" if !v2 => q.json_version = Some(1),
                "2" if v2 => (),
                _ => return Err(format!("{kind} 不支持指定的 --json-version")),
            },
            "--no-gc" => request.no_gc = true,
            "--test-runtime" if kind == "build" => probe = true,
            "--apply" if matches!(kind, "fix" | "rename") => q.apply = true,
            "--plan-id" if kind == "rename" => q.plan_id = Some(next()?),
            "--allow-public" if kind == "rename" => q.allow_public = true,
            "--to" if kind == "rename" => q.to = Some(next()?),
            "--patch" if kind == "impact" => q.patch = Some(next()?),
            "--why" if kind == "type" => q.why = true,
            "--diagnostic" if matches!(kind, "explain" | "context") => q.diagnostic = Some(next()?),
            "--span" if matches!(kind, "type" | "ownership") => {
                let range = next()?;
                let invalid = "--span 需要非空的 UTF-8 字节区间 start..end";
                let (start, end) = range.split_once("..").ok_or(invalid)?;
                let start = start.parse().map_err(|_| invalid)?;
                let end = end.parse().map_err(|_| invalid)?;
                if start >= end {
                    return Err(invalid.into());
                }
                q.span = Some((start, end));
            }
            "--offset" if !control => {
                q.offset = Some(next()?.parse().map_err(|_| "字节偏移应为非负整数")?)
            }
            "--file" if !control => q.file = Some(next()?.replace('\\', "/")),
            "--symbol" if !control => q.symbol = Some(next()?),
            "--name" if kind == "symbols" => q.name = Some(next()?),
            "--cursor" if !control || v2 => q.cursor = Some(next()?),
            "--level" if kind == "context" => q.level = Some(next()?),
            "--intent" if kind == "context" => q.intent = Some(next()?),
            "--max-bytes" if !control || v2 => {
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
    if q.symbol.is_some() && (q.offset.is_some() || q.file.is_some() || q.span.is_some()) {
        return Err("--symbol 和位置选择互斥".into());
    }
    if q.diagnostic.is_some() && kind != "explain" && q.intent.as_deref() != Some("fix") {
        return Err("--diagnostic 仅用于 explain 或 context --intent fix".into());
    }
    if kind == "build" && request.project {
        let snapshot = lite::workspace::snapshot(&request, &Overlay::new())?;
        request.no_gc |= snapshot.build_options()?.gc.as_deref() == Some("forbid");
    }
    Ok((request, q, probe))
}

fn legacy(request: &Request, q: &Query, probe: bool, as_json: bool) -> Result<ExitCode, String> {
    let kind = q.kind.as_str();
    let mut a = analysis::analyze(request, &Overlay::new())?;
    fix::classify(&mut a.diagnostics);
    let (status, result) = match kind {
        "rename" => rename::run(&a, q)?,
        "impact" => impact::run(&a, q)?,
        "fix" => fix::project(&a, q.apply)?,
        "check" | "api" | "build" => project(kind, &a)?,
        _ => lite::query::run(&a, q)?,
    };
    if kind == "build" && status == 0 {
        build(&a, probe)?;
    }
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

fn project(kind: &str, a: &Analysis) -> Result<(u8, Value), String> {
    let s = &a.snapshot;
    if !s.request.project && a.ok() && kind == "api" {
        return Ok((0, report::project_api(&a.checked[&s.selected[0]])));
    }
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
        let exe = if s.request.project {
            s.root
                .join(".lite")
                .join(target)
                .join(format!("{target}.exe"))
        } else {
            Path::new(&s.request.entry).with_extension("exe")
        };
        out["output"] = json!(exe);
        out["instances"] = checked.native.manifest(&checked.sources);
    }
    Ok((0, out))
}

// The report can be sized and validated before creating any output directory.
fn build(a: &Analysis, probe: bool) -> Result<(), String> {
    let s = &a.snapshot;
    if !s.request.no_gc && s.build_options()?.gc.as_deref() == Some("forbid") {
        return Err("构建过程中清单的 GC 约束已改变，请重新检查".into());
    }
    let target = &s.selected[0];
    let checked = &a.checked[target];
    let gc = checked.deps.requires_gc("Main");
    let plan = &checked.native;
    let io = plan.link_io();
    let ir = lite::codegen::emit_project(
        &plan.program,
        &plan.facts,
        &plan.reachable,
        &checked.sources,
        probe,
        io,
    )?;
    let instances = plan.manifest(&checked.sources).to_string();
    if s.request.project {
        let dir = s.root.join(".lite").join(target);
        native::build_target_with_instances(&dir, target, &ir, gc, probe, io, &instances)?;
    } else {
        let path = Path::new(&s.request.entry);
        native::build_with_instances(
            path,
            &ir,
            gc,
            probe,
            io,
            ir.contains("@lite_list_"),
            &instances,
        )?;
    }
    Ok(())
}
