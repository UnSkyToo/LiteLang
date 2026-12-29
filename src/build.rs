//! Configured seed builds. Always check the selected source union before
//! consulting the local artifact cache. Publication is a separate action.
use crate::{
    native,
    toolchain::{self, Toolchain, sha256 as hash},
};
use lite::{
    analysis::{self, Analysis},
    workspace::{self, Overlay, Snapshot},
};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    process::ExitCode,
    time::Instant,
};

mod cache;
mod options;
mod pipeline;
mod plan;
mod publish;
mod store;
use options::Options;
use store::Directory;

fn digest(v: &Value) -> Result<String, String> {
    hash(v.to_string().as_bytes())
}

fn resolve(o: &Options, a: &Analysis) -> Result<(BTreeMap<bool, Toolchain>, Value), String> {
    let mut tools = BTreeMap::new();
    let mut evidence = json!({});
    for checked in a.checked.values() {
        let gc = checked.deps.requires_gc("Main");
        let kind = if gc { "gc" } else { "base" };
        if evidence.get(kind).is_some() {
            continue;
        }
        match toolchain::resolve(&o.linker, &o.emit, gc, o.probe) {
            Ok(t) => {
                if o.locked {
                    t.verify_lock(&a.snapshot.root)?
                }
                evidence[kind] = t.report();
                tools.insert(gc, t);
            }
            Err(e) if o.plan && !o.locked => {
                evidence[kind] = json!({"status":"unknown","reason":e})
            }
            Err(e) => return Err(e),
        }
    }
    Ok((tools, evidence))
}

fn validate_outputs(rows: &[Value], dirs: &[Directory]) -> Result<Vec<fs::File>, String> {
    let mut handles = Vec::new();
    for (row, dir) in rows.iter().zip(dirs) {
        for (name, file) in row["files"].as_object().unwrap() {
            let path = dir.path.join(name);
            let (handle, data) = store::pin_artifact(&path, cache::MAX_FILE)
                .map_err(|e| format!("无法读取 {}，{e}", path.display()))?;
            if file["id"] != hash(&data)? || file["bytes"] != data.len() {
                return Err(format!("产物发布前复核失败 {}", path.display()));
            }
            handles.push(handle);
        }
    }
    Ok(handles)
}

fn execute(args: &[String], report: &mut Value) -> Result<u8, String> {
    let start = Instant::now();
    let (o, initial) = Options::parse(args)?;
    report["configuration"] = o.settings();
    report["locked"] = json!(o.locked);
    report["jobs"] = json!(o.jobs);
    let publication = if o.plan {
        None
    } else {
        let name = o.channel(&initial)?;
        Some(publish::Publication::observe(&initial.root, &name)?)
    };
    let a = analysis::analyze(&o.request, &Overlay::new())?;
    let s = &a.snapshot;
    if initial.root != s.root || initial.manifest != s.manifest || initial.selected != s.selected {
        report["publication"] = json!("superseded");
        return Err("构建配置或入口已改变".into());
    }
    drop(initial);
    report["snapshot"] = json!(s.fingerprint);
    if !a.ok() {
        report["status"] = json!("source_error");
        report["diagnostics"] = a.diagnostics_json();
        report["truncated"] = json!(a.truncated);
        if o.plan && o.budget.is_some() {
            *report = plan::page(&o, &a, report.clone())?;
            if report.get("required_bytes").is_some() {
                return Ok(2);
            }
        }
        return Ok(1);
    }
    let analysis_us = start.elapsed().as_micros();
    let (tools, evidence) = resolve(&o, &a)?;
    let Some(p) = publication else {
        *report = plan::render(&o, &a, &evidence, report.clone())?;
        return Ok(if report["ok"] == true { 0 } else { 2 });
    };
    let build = store::unique();
    report["build_id"] = json!(build);
    report["manifest"] = json!(p.manifest());
    let cache = cache::Cache {
        dir: if o.cache {
            Some(p.seed.child("cache", false)?)
        } else {
            None
        },
        capacity: o.capacity,
    };
    let work = p.seed.child(&format!("work-{build}"), true)?;
    report["work"] = json!(work.path);
    let version = p.version(&build)?;
    let outputs = (0..s.selected.len())
        .map(|i| version.child(&format!("t{i}"), true))
        .collect::<Result<Vec<_>, _>>()?;
    let graph = pipeline::Graph {
        opts: &o,
        analysis: &a,
        tools: &tools,
        cache: &cache,
        work: &work,
        outputs: &outputs,
        previous: &p.previous,
    };
    let ready = start.elapsed().as_micros();
    let mut rows = graph.run()?;
    let executed = start.elapsed().as_micros();
    let longest = rows
        .iter()
        .max_by_key(|r| r["elapsed_us"].as_u64())
        .unwrap();
    let critical = longest["elapsed_us"].as_u64().unwrap() as u128;
    let critical_target = longest["target"].clone();
    report["cache"] = cache.trim()?;
    if let Some(row) = rows.iter().find(|r| r["ok"] != true) {
        let message = format!(
            "目标 {} 失败，{}",
            row["target"],
            row["error"].as_str().unwrap()
        );
        report["outputs"] = json!(rows);
        report["tools"] = evidence;
        return Err(message);
    }
    let document = json!({"version":2,"backend":"seed","generation":build,"snapshot":s.fingerprint,
        "configuration":o.settings(),"tools":evidence,"outputs":rows});
    store::write_new(
        &version.path.join("build.json"),
        document.to_string().as_bytes(),
    )?;
    report["evidence"] = json!(version.path.join("build.json"));
    let _artifacts = validate_outputs(&rows, &outputs)?;
    p.commit(
        &document,
        || publish::recheck(&a, &tools, o.locked),
        &mut report["publication"],
    )?;
    // After the pointer switch there is no rollback. A cleanup failure
    // changes the cleanup field, never the successful publication state.
    report["generation"] = json!(build);
    report["cleanup"] = match work.cleanup(&[]) {
        Ok(()) => {
            report.as_object_mut().unwrap().remove("work");
            json!("clean")
        }
        Err(e) => json!(e),
    };
    if o.why {
        report["tools"] = evidence
    }
    for row in &mut rows {
        row["generation"] = json!(build);
        row["publication"] = json!("published");
        row["manifest"] = json!(p.manifest());
        row["status"] = json!("built");
        if !o.why {
            row.as_object_mut().unwrap().remove("files");
            for phase in row["phases"].as_array_mut().unwrap() {
                for key in ["files", "inputs", "evidence"] {
                    phase.as_object_mut().unwrap().remove(key);
                }
            }
        }
    }
    if o.request.all {
        report["outputs"] = json!(rows)
    } else {
        let mut row = rows.pop().unwrap();
        row.as_object_mut().unwrap().remove("cleanup");
        report
            .as_object_mut()
            .unwrap()
            .extend(row.as_object().unwrap().clone());
    }
    if o.timings {
        let total = start.elapsed().as_micros();
        report["timings"] = json!({"analysis_us":analysis_us,"toolchain_and_setup_us":ready-analysis_us,
            "workers_us":executed-ready,"publication_and_cleanup_us":total-executed,"elapsed_us":total,
            "critical_path_us":ready+critical+total-executed,"critical_target":critical_target,
            "workers":o.jobs.min(s.selected.len()).min(2)});
    }
    report["ok"] = json!(true);
    report["status"] = json!("built");
    Ok(0)
}

pub fn run(args: &[String], json: bool) -> Result<ExitCode, String> {
    let mut report = json!({"version":2,"backend":"seed","ok":false,"status":"failed","diagnostics":[],
        "publication":"not_published","cleanup":"not_needed"});
    let code = execute(args, &mut report).unwrap_or_else(|message| {
        if report["publication"] == "superseded" {
            report["status"] = json!("superseded")
        }
        if report.get("work").is_some() {
            report["cleanup"] = json!("retained")
        }
        report["diagnostics"] = json!([{"code":"E9001","message":message,"severity":"error",
            "reason":if message.contains("游标") {"invalid_cursor"}else{"tool_error"},
            "primary":Snapshot::manifest_location(&message),"related":[]}]);
        2
    });
    if json
        || args
            .iter()
            .any(|s| matches!(s.as_str(), "--json-version" | "--max-bytes"))
    {
        println!("{report}");
    } else if code != 0 {
        for error in report["diagnostics"].as_array().unwrap() {
            eprintln!(
                "lite error[{}] {} {}",
                error["code"].as_str().unwrap_or("?"),
                error["primary"],
                error["message"].as_str().unwrap_or_default()
            );
        }
    } else if args
        .iter()
        .any(|s| matches!(s.as_str(), "--plan" | "--why" | "--timings"))
    {
        println!("{report:#}");
    } else if let Some(rows) = report["outputs"].as_array() {
        for row in rows {
            println!("{}", row["output"].as_str().unwrap())
        }
    } else {
        println!("{}", report["output"].as_str().unwrap())
    }
    Ok(ExitCode::from(code))
}
