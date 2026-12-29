use super::*;
use cache::{Cache, Files};
use std::sync::atomic::{AtomicUsize, Ordering};

const TEMP_FILES: &[&str] = &[
    "program.ll",
    "verified.ll",
    "program.obj",
    "program.exe",
    "program.map",
    "program.pdb",
    "opt.stdout",
    "opt.stderr",
    "llc.stdout",
    "llc.stderr",
    "link.stdout",
    "link.stderr",
];

pub(super) fn inputs(a: &Analysis, target: &str) -> Value {
    let mut sources = json!({});
    // IR contains file indices in the names of site constants. Account
    // for shifts of a target's own files within the selected union.
    for (index, file) in a
        .snapshot
        .files
        .iter()
        .enumerate()
        .filter(|(_, f)| f.targets.iter().any(|t| t == target))
    {
        sources[&file.path] = json!({"id":file.fingerprint,"index":index,"module":file.module,"embedded":file.embedded});
    }
    sources
}

fn collect(dir: &Path, names: &[&str]) -> Result<Files, String> {
    names
        .iter()
        .map(|&name| {
            let bytes = store::read(&dir.join(name), cache::MAX_FILE)
                .map_err(|e| format!("无法复核 {name}，{e}"))?;
            Ok((name.to_owned(), bytes))
        })
        .collect()
}

fn compare(previous: &Value, phases: &mut [Value]) {
    for phase in phases {
        let before = previous
            .as_array()
            .and_then(|items| items.iter().find(|v| v["phase"] == phase["phase"]));
        if let Some(old) = before {
            let now = &phase["inputs"];
            let mut changed = std::collections::BTreeSet::new();
            for values in [&old["inputs"], now] {
                if let Some(fields) = values.as_object() {
                    for name in fields.keys() {
                        if name == "sources" {
                            if let Some(files) = fields[name].as_object() {
                                for f in files.keys() {
                                    if old["inputs"][name][f] != now[name][f] {
                                        changed.insert(f.to_owned());
                                    }
                                }
                            }
                        } else if old["inputs"][name] != now[name] {
                            changed.insert(name.to_owned());
                        }
                    }
                }
            }
            if !changed.is_empty() && phase["reason"] == "not_found" {
                phase["reason"] = json!("inputs_changed")
            }
            phase["changed"] = json!(changed);
            phase["output_changed"] = json!(old["files"] != phase["files"]);
        } else if phase["reason"] == "not_found" {
            phase["reason"] = json!("first_build")
        }
    }
}

pub(super) struct Graph<'a> {
    pub opts: &'a Options,
    pub analysis: &'a Analysis,
    pub tools: &'a BTreeMap<bool, Toolchain>,
    pub cache: &'a Cache,
    pub work: &'a Directory,
    pub outputs: &'a [Directory],
    pub previous: &'a Value,
}

impl Graph<'_> {
    fn compile(&self, index: usize, work: &Path, phases: &mut Vec<Value>) -> Result<Value, String> {
        let o = self.opts;
        let a = self.analysis;
        let target = &a.snapshot.selected[index];
        let checked = &a.checked[target];
        let plan = &checked.native;
        let gc = checked.deps.requires_gc("Main");
        let t = &self.tools[&gc];
        let opts = native::Options {
            gc,
            probe: o.probe,
            debug: o.debug,
            optimize: o.config.optimize.clone(),
            reproducible: true,
        };
        let common = json!({"seed":t.seed_id,"platform":o.config.platform,"abi":"lite-win64-6",
            "cpu":"x86-64","debug":o.debug,"gc":gc,"probe":o.probe});
        let mut files = self.cache.action(
            "emit",
            json!({"options":common,"target":target,"entry":a.snapshot.targets[target],
            "no_gc":o.config.no_gc,"sources":inputs(a,target)}),
            &["program.ll"],
            phases,
            || {
                let ir = lite::codegen::emit_project_with_lines(
                    &plan.program,
                    &plan.facts,
                    &plan.reachable,
                    &checked.sources,
                    o.probe,
                    plan.link_io(),
                    o.debug,
                )?;
                Ok((
                    Files::from([("program.ll".into(), ir.into_bytes())]),
                    json!({"io":plan.link_io()}),
                ))
            },
        )?;
        let ir = std::str::from_utf8(&files["program.ll"]).map_err(|_| "无效的 IR 缓存")?;
        let ir_id = hash(ir.as_bytes())?;
        let output = if o.emit == "llvm-ir" {
            let key = json!({"options":common,"ir":ir_id,"opt":t.opt_id});
            self.cache
                .action("verify", key, &["program.ll"], phases, || {
                    let evidence = native::verify(work, ir, t, &opts)?;
                    t.recheck()?;
                    Ok((files.clone(), evidence))
                })?;
            "ir"
        } else {
            let key = json!({"options":common,"ir":ir_id,"opt":t.opt_id,"llc":t.llc_id,"optimize":opts.optimize});
            let object = self
                .cache
                .action("object", key, &["program.obj"], phases, || {
                    let evidence = native::object(work, ir, t, &opts)?;
                    t.recheck()?;
                    Ok((collect(work, &["program.obj"])?, evidence))
                })?;
            if o.emit == "obj" {
                files = object;
                "object"
            } else {
                let obj = &object["program.obj"];
                let key = json!({"options":common,"object":hash(obj)?,"link":t.link_id,"linker":o.linker,
                    "icf":opts.optimize!="fast-build","brepro":opts.reproducible});
                let mut names = vec!["program.exe", "program.map"];
                if opts.debug {
                    names.push("program.pdb")
                }
                let linked = self.cache.action("link", key, &names, phases, || {
                    let path = work.join("program.obj");
                    if !path.try_exists().map_err(|e| e.to_string())? {
                        store::write_new(&path, obj)?
                    } else if store::read(&path, obj.len() as u64).map_err(|e| e.to_string())?
                        != *obj
                    {
                        return Err("对象文件已改变".into());
                    }
                    let evidence = native::link(work, t, &opts)?;
                    t.recheck()?;
                    Ok((collect(work, &names)?, evidence))
                })?;
                files.extend(object);
                files.extend(linked);
                files.insert(
                    "instances.json".into(),
                    plan.manifest(&checked.sources).to_string().into_bytes(),
                );
                "exe"
            }
        };
        let meta = cache::describe(&files)?;
        let mut artifacts = json!({});
        for (file, kind) in [
            ("program.ll", "ir"),
            ("program.obj", "object"),
            ("program.exe", "exe"),
            ("program.map", "map"),
            ("program.pdb", "pdb"),
            ("instances.json", "instances"),
        ] {
            if let Some(data) = files.get(file) {
                let path = self.outputs[index].path.join(file);
                store::write_new(&path, data)?;
                artifacts[kind] = json!(path);
            }
        }
        Ok(
            json!({"target":target,"gc":gc,"artifacts":artifacts,"output":artifacts[output],"files":meta}),
        )
    }

    fn task(&self, index: usize) -> Value {
        let start = Instant::now();
        let target = &self.analysis.snapshot.selected[index];
        let mut phases = Vec::new();
        let work = self.work.child(&format!("t{index}"), true);
        let result = work
            .as_ref()
            .map_err(Clone::clone)
            .and_then(|dir| self.compile(index, &dir.path, &mut phases));
        let mut row = match result {
            Ok(mut v) => {
                v["ok"] = json!(true);
                v["cleanup"] = match work.unwrap().cleanup(TEMP_FILES) {
                    Ok(()) => json!("clean"),
                    Err(e) => json!(e),
                };
                v
            }
            Err(e) => json!({"target":target,"ok":false,"error":e,"cleanup":"retained"}),
        };
        if let Some(old) = self.previous["outputs"]
            .as_array()
            .and_then(|rows| rows.iter().find(|r| r["target"] == *target))
        {
            compare(&old["phases"], &mut phases);
        } else {
            compare(&Value::Null, &mut phases)
        }
        row["phases"] = json!(phases);
        row["elapsed_us"] = json!(start.elapsed().as_micros());
        row
    }

    pub fn run(&self) -> Result<Vec<Value>, String> {
        let count = self.outputs.len();
        let next = AtomicUsize::new(0);
        // At most two concurrent large external tools per request. There is
        // no nested pool: each worker runs one ready target chain at a time.
        let mut results = std::thread::scope(|scope| {
            let mut workers = vec![];
            for _ in 0..self.opts.jobs.min(count).min(2) {
                workers.push(
                    std::thread::Builder::new()
                        .stack_size(8 * 1024 * 1024)
                        .spawn_scoped(scope, || {
                            let mut rows = vec![];
                            loop {
                                let i = next.fetch_add(1, Ordering::Relaxed);
                                if i >= count {
                                    break;
                                }
                                rows.push((i, self.task(i)));
                            }
                            rows
                        })
                        .map_err(|e| format!("无法启动构建线程，{e}"))?,
                );
            }
            let mut results = vec![];
            for worker in workers {
                results.extend(worker.join().map_err(|_| "构建线程内部错误")?)
            }
            Ok::<_, String>(results)
        })?;
        results.sort_by_key(|(i, _)| *i);
        Ok(results.into_iter().map(|(_, v)| v).collect())
    }
}
