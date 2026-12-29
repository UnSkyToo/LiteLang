//! Discover the selected union from raw imports, then freeze its file IDs.
//! Neither binding nor a target-specific merge may change this ordering.
use super::*;
use crate::{diag::Parsed, parser, project::standard};
use disk::Disk;
use locate::Locate;
use std::path::Path;

mod disk;
mod locate;
mod manifest;
pub use manifest::{BuildConfig, BuildOptions, Manifest, parse as parse_manifest};
#[cfg(test)]
mod tests;

pub fn snapshot(request: &Request, overlay: &Overlay) -> Result<Snapshot, String> {
    if !request.project && (request.all || request.target.is_some()) {
        return Err("--target 和 --all-targets 需要 --project".into());
    }
    if request.all && request.target.is_some() {
        return Err("--target 和 --all-targets 互斥".into());
    }
    let path = Path::new(&request.entry);
    if request.entry.ends_with(['/', '\\'])
        || request.entry.ends_with("/.")
        || request.entry.ends_with("\\.")
    {
        return Err("需要入口文件名".into());
    }
    if path.has_root() != path.is_absolute()
        || (!path.is_absolute() && request.entry.as_bytes().get(1) == Some(&b':'))
    {
        return Err("需要相对路径或含驱动器的绝对路径".into());
    }
    let entry = path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or("需要入口文件名")?;
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let root = parent
        .canonicalize()
        .map_err(|e| format!("无法定位入口目录 {}，{e}", parent.display()))?;
    let mut disk = Disk::new(&root);
    let (manifest, source, targets) = if request.project {
        if !disk.sibling(entry)? {
            return Err(format!("找不到清单 {entry}，请核对文件名大小写"));
        }
        let bytes = disk.read(entry)?;
        let config = manifest::parse(entry, &bytes)?;
        (Some(bytes), Some(config.source), config.targets)
    } else {
        let module = if request.api && standard(&request.entry).is_some() {
            entry
        } else {
            let stem = entry
                .strip_suffix(".lite")
                .filter(|s| !s.is_empty())
                .ok_or("需要一个 .lite 文件或内嵌标准模块")?;
            // A user file named std.io.lite must never acquire std.io's identity.
            if standard(stem).is_some() {
                entry
            } else {
                stem
            }
        };
        (
            None,
            None,
            BTreeMap::from([(entry.to_owned(), module.to_owned())]),
        )
    };
    let selected = match &request.target {
        Some(target) if targets.contains_key(target) => vec![target.clone()],
        Some(target) => return Err(format!("清单中没有目标 {target}")),
        None if request.all || targets.len() == 1 => targets.keys().cloned().collect(),
        None => return Err("多个目标需要指定 --target 或 --all-targets".into()),
    };
    let mut modules = BTreeMap::<String, Module>::new();
    for target in &selected {
        let start = &targets[target];
        let mut pending = vec![start.clone()];
        while let Some(name) = pending.pop() {
            let module = match modules.entry(name.clone()) {
                std::collections::btree_map::Entry::Occupied(found) => found.into_mut(),
                std::collections::btree_map::Entry::Vacant(slot) => {
                    let root_file = (!request.project && &name == start).then_some(entry);
                    slot.insert(discover(
                        &mut disk,
                        source.as_deref(),
                        &name,
                        root_file,
                        overlay,
                    )?)
                }
            };
            if module.files.is_empty() && &name == start {
                return Err(format!(
                    "无法加载目标 {target} 的入口模块 {name}，请核对路径、大小写和 .lite 文件"
                ));
            }
            if module.targets.last() == Some(target) {
                continue;
            }
            module.targets.push(target.clone());
            for (_, parsed) in &module.files {
                for import in &parsed.program.imports {
                    if valid(&import.text, request.project) {
                        pending.push(import.text.clone());
                    }
                }
            }
        }
    }
    let mut files = Vec::new();
    let mut diagnostics = Vec::new();
    let mut truncated = false;
    let mut missing = Vec::new();
    let mut append = |name: String, module: Module| {
        if module.files.is_empty() {
            missing.push((name, module.targets));
            return;
        }
        for (mut input, mut parsed) in module.files {
            parsed.locate(files.len());
            truncated |= parsed.truncated;
            diagnostics.append(&mut parsed.diagnostics);
            input.tree = parsed.program;
            input.targets = module.targets.clone();
            files.push(input);
        }
    };
    if !request.project {
        let start = &targets[entry];
        append(start.clone(), modules.remove(start).unwrap());
    }
    for (name, module) in modules {
        append(name, module);
    }
    for key in overlay.keys() {
        if !files.iter().any(|f| !f.embedded && f.path == *key) {
            return Err(format!("覆盖层只能替换本次加载的用户源码，拒绝 {key}"));
        }
    }
    check_imports(
        &files,
        selected.iter().map(|t| targets[t].as_str()),
        request.project,
        &mut diagnostics,
    );
    diagnostics.sort_by_key(|d| (d.primary.file, d.primary.start, d.code, d.primary.end));

    // Length-delimited via JSON. Include only visited directories and relevant
    // members. Adding an unrelated file must not invalidate an editor cursor.
    let members: Vec<_> = files
        .iter()
        .map(|f| (&f.module, &f.path, &f.targets, f.embedded, &f.fingerprint))
        .collect();
    let manifest_hash = manifest.as_deref().map(crate::fingerprint).transpose()?;
    let key = serde_json::to_vec(&(
        env!("CARGO_PKG_VERSION"),
        entry,
        &root,
        manifest_hash,
        &selected,
        request.no_gc,
        request.api,
        &disk.identities,
        members,
        missing,
    ))
    .map_err(|e| format!("无法编码快照，{e}"))?;
    let fingerprint = crate::fingerprint(&key)?;
    Ok(Snapshot {
        request: request.clone(),
        root,
        manifest,
        targets,
        selected,
        files,
        fingerprint,
        diagnostics,
        truncated,
    })
}

fn valid(name: &str, project: bool) -> bool {
    standard(name).is_some() || (manifest::user_module(name) && (project || !name.contains('.')))
}

#[derive(Default)]
struct Module {
    files: Vec<(Input, Parsed)>,
    targets: Vec<String>,
}

fn discover(
    disk: &mut Disk<'_>,
    source: Option<&str>,
    name: &str,
    root_file: Option<&str>,
    overlay: &Overlay,
) -> Result<Module, String> {
    let embedded = standard(name);
    let paths = if embedded.is_some() {
        vec![name.to_owned()]
    } else if let Some(source) = source {
        disk.module(source, name)?
    } else {
        let path = root_file.map_or_else(|| format!("{name}.lite"), str::to_owned);
        if disk.sibling(&path)? {
            vec![path]
        } else {
            vec![]
        }
    };
    let mut module = Module::default();
    for path in paths {
        let bytes = if let Some(text) = embedded {
            text.as_bytes().to_owned()
        } else {
            let disk_bytes = disk.read(&path)?;
            if let Some(edit) = overlay.get(&path) {
                if edit.len() > disk::LIMIT {
                    return Err(format!("{path} 的替换内容超过 64 MiB 读取上限"));
                }
                edit.clone()
            } else {
                disk_bytes
            }
        };
        let fingerprint = crate::fingerprint(&bytes)?;
        let (text, parsed, invalid) = parse(&bytes);
        let input = Input {
            path,
            module: name.into(),
            targets: vec![],
            bytes,
            text,
            tree: Program::default(),
            fingerprint,
            embedded: embedded.is_some(),
            invalid,
        };
        module.files.push((input, parsed));
    }
    Ok(module)
}

fn parse(bytes: &[u8]) -> (String, Parsed, bool) {
    let error = match std::str::from_utf8(bytes) {
        Ok(text) => return (text.to_owned(), parser::recover(text, 0), false),
        Err(error) => error,
    };
    let start = error.valid_up_to();
    let end = error.error_len().map_or(bytes.len(), |n| start + n);
    let text = String::from_utf8_lossy(bytes).into_owned();
    // A provider either returns a complete UTF-8 source or reports a byte
    // range. A prefix of a rejected file must not import more files or
    // supply declarations to clients. Keep the bytes for the input snapshot.
    let mut parsed = parser::recover("", 0);
    let mut d = Diagnostic::new("E0000", Span::new(start, end), "源码包含无效的 UTF-8 字节");
    d.recovery = Some("stop");
    parsed.diagnostics.push(d);
    (text, parsed, true)
}

fn check_imports<'a>(
    files: &'a [Input],
    roots: impl Iterator<Item = &'a str>,
    project: bool,
    diagnostics: &mut Vec<Diagnostic>,
) {
    let mut edges = BTreeMap::<&str, Vec<&Name>>::new();
    for input in files {
        edges
            .entry(&input.module)
            .or_default()
            .extend(&input.tree.imports);
    }
    // Only an edge to an active ancestor closes a cycle. Each frame carries
    // its incoming import, so multi-file cycles retain every concrete span.
    let mut seen = std::collections::BTreeSet::new();
    let mut active = BTreeMap::new();
    for root in roots {
        if !seen.insert(root) {
            continue;
        }
        active.insert(root, 0);
        let mut stack = vec![(root, edges[root].iter(), Span::default())];
        while let Some((name, imports, _)) = stack.last_mut() {
            let Some(import) = imports.next() else {
                active.remove(name);
                stack.pop();
                continue;
            };
            let to = import.text.as_str();
            if !valid(to, project) || !edges.contains_key(to) {
                diagnostics.push(Diagnostic::new(
                    "E0601",
                    import.span,
                    format!("无法加载模块 {to}，请核对导入路径和文件名大小写"),
                ));
            } else if let Some(&start) = active.get(to) {
                let chain = stack[start..]
                    .iter()
                    .map(|f| f.0)
                    .chain([to])
                    .collect::<Vec<_>>()
                    .join(" → ");
                let mut d = Diagnostic::new("E0603", import.span, format!("循环导入 {chain}"));
                for (_, _, span) in &stack[start + 1..] {
                    d = d.related(*span, "import");
                }
                diagnostics.push(d);
            } else if seen.insert(to) {
                active.insert(to, stack.len());
                stack.push((to, edges[to].iter(), import.span));
            }
        }
    }
}
