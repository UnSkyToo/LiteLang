//! One fresh check, at most one verified batch. Never consume a previous
//! preview or use a diagnostic's display path to open a file.
mod advice;
mod fingerprint;
mod plan;
mod project_fix;
pub use project_fix::project;
pub(crate) mod transaction;

use fingerprint::fingerprint;
use lite::workspace::{self, Overlay, Request};
use lite::{
    CheckedProgram, ProjectError,
    diag::Diagnostic,
    project::{self, Provider, Sources},
    report,
};
use plan::Plan;
use serde_json::{Value, json};
use std::{io, path::Path, process::ExitCode};
use transaction::Input;

pub fn classify(diagnostics: &mut [Diagnostic]) {
    diagnostics.iter_mut().for_each(advice::classify);
}

struct Check {
    sources: Sources,
    errors: Vec<Diagnostic>,
    report: Value,
}

impl Check {
    fn from(result: Result<CheckedProgram, ProjectError>) -> Result<Self, String> {
        match result {
            Ok(checked) => Ok(Self {
                report: report::project_status(&checked),
                sources: checked.sources,
                errors: vec![],
            }),
            Err(ProjectError::Source(sources, mut errors)) => {
                classify(&mut errors);
                // Sort before assigning plan ids, exactly as for check/build.
                let report = report::project_errors(&sources, &mut errors);
                Ok(Self {
                    sources,
                    errors,
                    report,
                })
            }
            Err(ProjectError::Tool(message)) => Err(message),
        }
    }

    fn print(&mut self) {
        eprint!("{}", report::project_text(&self.sources, &mut self.errors));
        for (index, d) in self.errors.iter().enumerate() {
            if d.fixes.is_empty() {
                eprintln!("  第 {} 项 {} 没有可靠修复，保留原文", index + 1, d.code);
            }
            for fix in &d.fixes {
                if fix.applicability != "automatic" {
                    eprintln!(
                        "  第 {} 项 {} 仅供参考，{} — {}",
                        index + 1,
                        d.code,
                        fix.title,
                        fix.effects.join("，")
                    );
                }
            }
        }
    }
}

#[derive(Default)]
struct Batch {
    files: Vec<Input>,
    inputs: Vec<Value>,
    plan: Plan,
    validation: Option<Check>,
    failed_input: Option<String>,
    snapshot: Option<String>,
    request: Option<Request>,
    _directory: Option<std::fs::File>,
}

impl Provider for Batch {
    fn sibling(&self, name: &str) -> io::Result<Vec<u8>> {
        // The loader validates names and supplies embedded modules itself.
        self.files
            .iter()
            .skip(1)
            .find(|i| i.name().strip_suffix(".lite") == Some(name))
            .map(|i| i.result().to_vec())
            .ok_or_else(|| io::ErrorKind::NotFound.into())
    }
}

impl Batch {
    fn prepare(&mut self, entry: &str, before: &Check, no_gc: bool) -> Result<(), String> {
        let path = Path::new(entry);
        let dir = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."))
            .canonicalize()
            .map_err(|e| e.to_string())?;
        self._directory = Some(transaction::pin_directory(&dir).map_err(|e| e.to_string())?);
        let mut editable = vec![];
        for (id, s) in before.sources.files.iter().enumerate() {
            let embedded = project::standard(&s.path).is_some();
            let bytes = if embedded {
                editable.push(None);
                s.text.as_bytes()
            } else {
                let name = if id == 0 {
                    path.file_name()
                        .and_then(|f| f.to_str())
                        .ok_or("无效入口")?
                        .to_owned()
                } else {
                    format!("{}.lite", s.module)
                };
                if name != s.path {
                    return Err(format!("无法确认模块身份 {}", s.path));
                }
                self.failed_input = Some(name.clone());
                let input = Input::capture(&dir, &name).map_err(|e| format!("{name}，{e}"))?;
                if String::from_utf8_lossy(&input.original) != s.text {
                    return Err(format!("检查期间文件已变更 {name}"));
                }
                editable.push(
                    std::str::from_utf8(&input.original)
                        .is_ok()
                        .then_some(s.text.as_str()),
                );
                self.files.push(input);
                self.failed_input = None;
                self.files.last().unwrap().original.as_slice()
            };
            self.inputs.push(json!({"file":s.path,"embedded":embedded,
                "bytes":bytes.len(),"fingerprint":fingerprint(bytes)?}));
        }
        self.plan.select(&before.errors, &editable)?;
        let request = Request {
            entry: entry.into(),
            no_gc,
            ..Default::default()
        };
        let snapshot = workspace::snapshot(&request, &Overlay::new())?;
        if snapshot.files.len() != self.inputs.len()
            || self.inputs.iter().any(|input| {
                !snapshot
                    .files
                    .iter()
                    .any(|f| input["file"] == f.path && input["fingerprint"] == f.fingerprint)
            })
        {
            return Err("修复期间的源码输入与工作区快照不一致".into());
        }
        self.snapshot = Some(snapshot.fingerprint);
        self.request = Some(request);
        Ok(())
    }

    fn apply(&mut self, before: &Check, no_gc: bool) -> Result<(), String> {
        if self.plan.selected.is_empty() {
            return Ok(());
        }
        if before.sources.truncated {
            return Err("原始诊断已截断，拒绝写入".into());
        }
        if before
            .errors
            .iter()
            .any(|d| matches!(d.code, "E0000" | "E0601"))
        {
            return Err("源码编码或导入有误，无法核对全部输入".into());
        }
        let mut inputs = self.files.iter_mut();
        for (id, s) in before.sources.files.iter().enumerate() {
            if project::standard(&s.path).is_none() {
                inputs.next().unwrap().updated = self.plan.patch(id, &s.text);
            }
        }
        let entry = self.files.first().ok_or("缺少用户源码")?;
        let checked = Check::from(lite::check_sources(
            entry.name(),
            entry.result(),
            self,
            false,
            no_gc,
        ))?;
        self.validation = Some(checked);
        let after = self.validation.as_ref().unwrap();
        if after.sources.truncated {
            return Err("复查诊断已截断，拒绝写入".into());
        }
        let old = &before.sources.files;
        let new = &after.sources.files;
        if old.len() != new.len()
            || !old.iter().zip(new).all(|(a, b)| {
                a.path == b.path
                    && a.module == b.module
                    && a.imports
                        .iter()
                        .map(|i| &i.text)
                        .eq(b.imports.iter().map(|i| &i.text))
            })
        {
            return Err("复查时模块图发生变化".into());
        }
        self.plan.verify(&before.errors, &after.errors)?;
        // Match the project writer: revalidate the graph and identities at
        // both transaction boundaries. Final reads hold the edited files
        // open, so restore only their intentional bytes in the digest.
        let request = self.request.as_ref().ok_or("缺少修复入口")?;
        let originals: Overlay = self
            .files
            .iter()
            .filter(|i| i.updated.is_some())
            .map(|i| (i.name().to_owned(), i.original.clone()))
            .collect();
        let empty = Overlay::new();
        transaction::commit_checked(&mut self.files, &mut |_| Ok(()), |written| {
            let current = workspace::snapshot(request, if written { &originals } else { &empty })?;
            if self.snapshot.as_ref() != Some(&current.fingerprint) {
                return Err("修复期间文件身份或输入发生变化".into());
            }
            Ok(())
        })
    }
}

pub fn run(file: &str, no_gc: bool, apply: bool, json_output: bool) -> Result<ExitCode, String> {
    let mut before = Check::from(lite::check_project(file, false, no_gc))?;
    let mut batch = Batch::default();
    let result = batch.prepare(file, &before, no_gc).and_then(|()| {
        if apply {
            batch.apply(&before, no_gc)
        } else {
            Ok(())
        }
    });
    let applied = batch.files.iter().any(|file| file.status == "applied");
    let current = if applied {
        batch.validation.as_ref().unwrap()
    } else {
        &before
    };
    let mut output = current.report.clone();
    let code = if let Err(message) = &result {
        output["ok"] = json!(false);
        output["diagnostics"].as_array_mut().unwrap().push(json!({
            "code":"E9002","phase":"toolchain","severity":"error","message":message,
            "primary":null,"related":[],"suggestions":[],"fixes":[]
        }));
        if let Some(after) = &batch.validation {
            output["validation"] = after.report.clone();
        }
        ExitCode::from(2)
    } else if output["ok"] == true {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    };

    let (groups, skipped) = describe(&before.report);
    if json_output {
        if let Some(base) = &batch.snapshot {
            output["snapshot"] = json!(base);
            output["changeset"] = batch.plan.changeset(
                base,
                batch.inputs.iter().enumerate().map(|(id, f)| {
                    (
                        id,
                        f["file"].as_str().unwrap().into(),
                        f["fingerprint"].as_str().unwrap().into(),
                    )
                }),
            );
        }
        // Plans refer to the original diagnostic ids, even after successful
        // edits have changed every position in the remaining diagnostics.
        if applied {
            output["original"] = before.report;
        }
        output["mode"] = json!(if apply { "apply" } else { "preview" });
        output["applied"] = json!(applied);
        output["inputs"] = Value::Array(batch.inputs);
        output["groups"] = Value::Array(groups);
        output["conflicts"] = json!(batch.plan.conflicts);
        output["skipped"] = Value::Array(skipped);
        let mut files = batch
            .files
            .iter()
            .map(|f| {
                let backup = f
                    .backup
                    .as_ref()
                    .and_then(|p| p.file_name())
                    .and_then(|n| n.to_str());
                json!({"file":f.name(),"status":f.status,"error":f.error,"backup":backup})
            })
            .collect::<Vec<_>>();
        if let Some(name) = batch.failed_input {
            files.push(json!({"file":name,"status":"failed","error":result.err(),"backup":null}));
        }
        output["files"] = Value::Array(files);
        println!("{output}");
    } else {
        before.print();
        for input in &batch.inputs {
            println!(
                "{} {}",
                input["file"].as_str().unwrap(),
                input["fingerprint"].as_str().unwrap()
            );
        }
        println!(
            "{}，{} 组自动修复，跳过 {} 项",
            if apply {
                "应用"
            } else {
                "预览（未写入）"
            },
            groups.len(),
            skipped.len()
        );
        for file in &batch.files {
            println!("{} {}", file.name(), file.status);
            if let Some(backup) = &file.backup {
                eprintln!("已保留备份 {}", backup.display());
            }
        }
        if let Some(after) = &mut batch.validation {
            println!("内存复查剩余 {} 个错误", after.errors.len());
            after.print();
        }
        if let Err(message) = result {
            eprintln!("lite error[E9002] {message}");
        }
    }
    Ok(code)
}

fn describe(report: &Value) -> (Vec<Value>, Vec<Value>) {
    let mut groups = vec![];
    let mut skipped = vec![];
    for d in report["diagnostics"].as_array().unwrap() {
        let id = &d["id"];
        let fixes = d["fixes"].as_array().unwrap();
        if fixes.is_empty() {
            skipped.push(json!({"diagnostic":id,"reason":"no_reliable_fix"}));
        }
        for fix in fixes {
            if fix["applicability"] == "automatic" {
                groups.push(json!({"diagnostic":id,"title":fix["title"],
                    "effects":fix["effects"],"edits":fix["edits"]}));
            } else {
                skipped.push(json!({"diagnostic":id,"reason":fix["applicability"],"fix":fix}));
            }
        }
    }
    (groups, skipped)
}
