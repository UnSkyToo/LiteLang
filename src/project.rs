//! File-mode discovery and lowering of one target's modules for type checking.
//! A project snapshot owns the raw trees and assigns file IDs across targets.
use crate::{ProjectError, ast::*, diag::Diagnostic, parser};
use std::collections::BTreeMap;
use std::path::Path;
use std::{fs, io};

mod resolve;
#[cfg(test)]
mod tests;
pub(crate) mod tokens;

#[derive(Debug, Default)]
pub struct Sources {
    pub files: Vec<Source>,
    /// First file of the entry module. Project dependencies can precede it.
    pub entry_file: FileId,
    /// Recoverable failures belong to the same snapshot as the partial tree.
    pub diagnostics: Vec<Diagnostic>,
    pub truncated: bool,
}

#[derive(Debug)]
pub struct Source {
    pub path: String,
    pub module: String,
    pub text: String,
    pub imports: Vec<Name>,
}

impl Sources {
    pub(crate) fn sort(&self, errors: &mut [Diagnostic]) {
        // A missing Main has no declaration span of its own.
        for error in errors
            .iter_mut()
            .filter(|d| d.code == "E0102" && d.primary == Span::default())
        {
            error.primary.file = self.entry_file;
        }
        // The type checker has the end of the receiver, but the AST does
        // not store the opening bracket. Resolve that token in the original
        // snapshot before ordering or assigning diagnostic IDs. A comment
        // between the receiver and the subscript may itself contain '['.
        for error in errors.iter_mut().filter(|d| d.code == "E0008") {
            let at = &mut error.primary;
            if let Some(tail) = self.files.get(at.file).and_then(|f| f.text.get(at.start..))
                && let Ok(next) = parser::lexer::Lexer::new(tail, at.file).next_token()
                && next.text == "["
            {
                at.end = at.start + next.span.end;
                at.start += next.span.start;
            }
        }
        let path = |span: Span| self.files.get(span.file).map_or("", |f| f.path.as_str());
        errors.sort_by(|a, b| {
            (path(a.primary), a.primary.start, a.code, a.primary.end).cmp(&(
                path(b.primary),
                b.primary.start,
                b.code,
                b.primary.end,
            ))
        });
    }
}

/// Providers are queried only for validated sibling module names. Embedded
/// standard modules and the supplied entry never go through this interface.
pub trait Provider {
    fn sibling(&self, name: &str) -> io::Result<Vec<u8>>;
}

struct Directory<'a>(&'a Path);

impl Provider for Directory<'_> {
    fn sibling(&self, name: &str) -> io::Result<Vec<u8>> {
        let target = format!("{name}.lite");
        // read_dir checks case even on Windows, without interpreting aliases.
        for entry in fs::read_dir(self.0)? {
            let entry = entry?;
            if entry.file_name() == target.as_str() && entry.file_type()?.is_file() {
                return fs::read(entry.path());
            }
        }
        Err(io::ErrorKind::NotFound.into())
    }
}

// The Rust reference accepts only the old language. Its library must remain
// byte-identical to the one used to construct its historical toolchain lock.
pub fn standard(name: &str) -> Option<&'static str> {
    match name {
        "std.ascii" => Some(include_str!("../tests/fixtures/v07/std/ascii.lite")),
        "std.binary" => Some(include_str!("../tests/fixtures/v07/std/binary.lite")),
        "std.process" => Some(include_str!("../tests/fixtures/v07/std/process.lite")),
        "std.io" => Some(include_str!("../tests/fixtures/v07/std/io.lite")),
        "std.identity" => Some(include_str!("../tests/fixtures/v07/std/identity.lite")),
        "std.fs" => Some(include_str!("../tests/fixtures/v07/std/fs.lite")),
        "std.path" => Some(include_str!("../tests/fixtures/v07/std/path.lite")),
        "std.env" => Some(include_str!("../tests/fixtures/v07/std/env.lite")),
        _ => None,
    }
}

pub(crate) fn load(entry: &str, api: bool) -> Result<(Sources, Program), ProjectError> {
    let path = Path::new(entry);
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let provider = Directory(parent);
    if api && entry.starts_with("std.") && !entry.ends_with(".lite") {
        let text =
            standard(entry).ok_or_else(|| ProjectError::Tool(format!("未知标准模块 {entry}")))?;
        return load_sources(entry, text.as_bytes(), &provider, api);
    }
    if path.extension().is_none_or(|ext| ext != "lite") {
        return Err(ProjectError::Tool(
            "需要一个 .lite 文件或内嵌标准模块".into(),
        ));
    }
    let name = path.file_name().unwrap().to_string_lossy();
    let bytes = fs::read(path).map_err(|e| ProjectError::Tool(format!("无法读取 {entry}，{e}")))?;
    load_sources(&name, &bytes, &provider, api)
}

type Imports = BTreeMap<String, (String, Span)>;

struct Unit {
    tree: Program,
    imports: Imports,
    embedded: bool,
}

impl Unit {
    fn new(tree: Program, embedded: bool, errors: &mut Vec<Diagnostic>) -> Self {
        let mut imports = Imports::new();
        let mut paths = BTreeMap::new();
        for path in &tree.imports {
            let (alias, site) = qualifier(&tree, path);
            if let Some(&(_, first)) = imports.get(alias) {
                errors.push(
                    Diagnostic::new("E0602", site, format!("重复导入或限定名冲突 {alias}"))
                        .related(first, "previous_import"),
                );
            } else {
                if let Some(&first) = paths.get(&path.text) {
                    errors.push(
                        Diagnostic::new("E0602", site, format!("重复导入 {}", path.text))
                            .related(first, "previous_import"),
                    );
                } else {
                    paths.insert(&path.text, site);
                }
                imports.insert(alias.into(), (path.text.clone(), site));
            }
        }
        Self {
            tree,
            imports,
            embedded,
        }
    }
}

fn qualifier<'a>(tree: &'a Program, path: &'a Name) -> (&'a str, Span) {
    if let Some(alias) = tree.aliases.get(&path.span) {
        return (&alias.text, alias.span);
    }
    let last = path.text.rsplit('.').next().unwrap();
    (
        last,
        Span {
            start: path.span.end - last.len(),
            ..path.span
        },
    )
}

#[derive(Default)]
struct Loader {
    sources: Sources,
    units: Vec<Unit>,
    ids: BTreeMap<String, FileId>,
    errors: Vec<Diagnostic>,
}

impl Loader {
    fn parse(&mut self, module: &str, path: &str, bytes: &[u8]) -> FileId {
        let file = self.units.len();
        self.ids.insert(module.to_owned(), file);
        let (text, mut parsed) = match std::str::from_utf8(bytes) {
            Ok(text) => (text.to_owned(), parser::recover(text, file)),
            Err(error) => {
                let start = error.valid_up_to();
                let end = error.error_len().map_or(bytes.len(), |n| start + n);
                let mut d = Diagnostic::new(
                    "E0000",
                    Span::at(file, start, end),
                    "源码包含无效的 UTF-8 字节",
                );
                d.recovery = Some("stop");
                // The replacement character is for display only. Never parse
                // lossy bytes or propose an edit at the artificial EOF.
                let text = String::from_utf8_lossy(bytes).into_owned();
                let mut parsed = parser::recover(&text[..start], file);
                parsed.diagnostics.retain_mut(|error| {
                    error.fixes.clear();
                    if error.primary.start < start {
                        return true;
                    }
                    // A path or declaration closed only because of the bad
                    // byte is not a confirmed import or a usable definition.
                    if let Some((at, token)) = &error.inserted {
                        let tree = &mut parsed.program;
                        match token.as_str() {
                            ";" => {
                                tree.imports.retain(|i| {
                                    tree.aliases.get(&i.span).map_or(i.span.end, |a| a.span.end)
                                        != at.start
                                });
                                tree.aliases.retain(|_, alias| alias.span.end != at.start);
                            }
                            "}" => {
                                tree.types.retain(|t| t.span.end != at.start);
                                tree.enums.retain(|e| e.span.end != at.start);
                                tree.interfaces.retain(|i| i.span.end != at.start);
                                tree.functions.retain(|f| f.span.end != at.start);
                            }
                            _ => {}
                        }
                    }
                    false
                });
                parsed.diagnostics.push(d);
                (text, parsed)
            }
        };
        self.errors.append(&mut parsed.diagnostics);
        self.sources.truncated |= parsed.truncated;
        let tree = parsed.program;
        self.sources.files.push(Source {
            module: module.into(),
            path: path.into(),
            text,
            imports: tree.imports.clone(),
        });
        let embedded = path == module && standard(module).is_some_and(|s| s.as_bytes() == bytes);
        self.units.push(Unit::new(tree, embedded, &mut self.errors));
        file
    }

    fn visit_imports(&mut self, provider: &dyn Provider) -> Result<(), ProjectError> {
        // Explicit DFS stack keeps deep import chains off the native stack.
        let mut active = BTreeMap::from([(0, 0)]);
        let mut stack = vec![(0, 0, Span::default())];
        while let Some(&mut (file, ref mut next, _)) = stack.last_mut() {
            let Some(import) = self.sources.files[file].imports.get(*next).cloned() else {
                stack.pop();
                active.remove(&file);
                continue;
            };
            *next += 1;
            let name = import.text.as_str();
            let site = import.span;
            let unit = &self.units[file];
            let (alias, alias_site) = qualifier(&unit.tree, &import);
            if name == "std" || (!valid_segment(name) && standard(name).is_none()) {
                self.errors.push(Diagnostic::new(
                    "E0601",
                    site,
                    format!("无效的导入路径 {name}，请使用小写同级模块或标准模块"),
                ));
                continue;
            }
            if unit.imports[alias].1 != alias_site {
                continue;
            }
            let before = self.units.len();
            let id = if let Some(&id) = self.ids.get(name) {
                id
            } else if let Some(source) = standard(name) {
                self.parse(name, name, source.as_bytes())
            } else {
                match provider.sibling(name) {
                    Ok(bytes) => self.parse(name, &format!("{name}.lite"), &bytes),
                    Err(error) if error.kind() == io::ErrorKind::NotFound => {
                        self.errors.push(Diagnostic::new(
                            "E0601",
                            site,
                            format!("无法加载同目录模块 {name}.lite，请核对文件名大小写。{error}"),
                        ));
                        continue;
                    }
                    Err(error) => {
                        return Err(ProjectError::Tool(format!(
                            "无法读取同目录模块 {name}.lite，{error}"
                        )));
                    }
                }
            };
            if let Some(&start) = active.get(&id) {
                let chain = stack[start..]
                    .iter()
                    .map(|&(key, _, _)| self.sources.files[key].module.as_str())
                    .chain([name])
                    .collect::<Vec<_>>()
                    .join(" → ");
                let mut d = Diagnostic::new("E0603", site, format!("循环导入 {chain}"));
                for &(_, _, span) in &stack[start + 1..] {
                    d = d.related(span, "import");
                }
                self.errors.push(d);
            } else if id == before {
                active.insert(id, stack.len());
                stack.push((id, 0, site));
            }
        }
        Ok(())
    }
}

fn valid_segment(s: &str) -> bool {
    s.as_bytes().first().is_some_and(u8::is_ascii_lowercase)
        && s.bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'_')
}

pub(crate) fn load_sources(
    entry: &str,
    bytes: &[u8],
    provider: &dyn Provider,
    api: bool,
) -> Result<(Sources, Program), ProjectError> {
    let mut loader = Loader::default();
    let module = entry.strip_suffix(".lite").unwrap_or(entry);
    loader.parse(
        if entry.ends_with(".lite") && standard(module).is_some() {
            entry
        } else {
            module
        },
        entry,
        bytes,
    );
    loader.visit_imports(provider)?;
    loader.sources.diagnostics = loader.errors;
    let root = loader.sources.files[0].module.clone();
    Ok(finish(
        loader.sources,
        loader.units.into_iter().enumerate().collect(),
        &root,
        api,
    ))
}

/// Preserve union file IDs, even when the entry is not file zero. Only trees
/// in the selected closure are copied and rewritten. No provider is consulted.
pub fn assemble(snapshot: &crate::workspace::Snapshot, target: &str) -> (Sources, Program) {
    let selected = |file: &crate::workspace::Input| file.targets.iter().any(|t| t == target);
    let root = &snapshot.targets[target];
    let mut sources = Sources {
        entry_file: snapshot
            .files
            .iter()
            .position(|file| selected(file) && file.module == *root)
            .unwrap_or_default(),
        files: snapshot
            .files
            .iter()
            .map(|file| Source {
                path: file.path.clone(),
                module: file.module.clone(),
                text: file.text.clone(),
                imports: file.tree.imports.clone(),
            })
            .collect(),
        diagnostics: snapshot
            .diagnostics
            .iter()
            .filter(|d| snapshot.files.get(d.primary.file).is_none_or(selected))
            .cloned()
            .collect(),
        truncated: snapshot.truncated,
    };
    let mut units = Vec::new();
    for (id, file) in snapshot
        .files
        .iter()
        .enumerate()
        .filter(|(_, f)| selected(f))
    {
        let embedded = file.embedded
            && file.path == file.module
            && standard(&file.module).is_some_and(|s| s == file.text && s.as_bytes() == file.bytes);
        units.push((
            id,
            Unit::new(file.tree.clone(), embedded, &mut sources.diagnostics),
        ));
    }
    finish(
        sources,
        units,
        root,
        snapshot.request.api && !snapshot.request.project,
    )
}

fn finish(
    mut sources: Sources,
    units: Vec<(FileId, Unit)>,
    root: &str,
    api: bool,
) -> (Sources, Program) {
    let mut errors = std::mem::take(&mut sources.diagnostics);
    let mut program = resolve::merge(&sources, units, root, &mut errors);
    sources.sort(&mut errors);
    sources.diagnostics = errors;
    program.allow_library = api && !program.functions.iter().any(|f| f.name.text == "Main");
    add_builtins(&mut program);
    (sources, program)
}

pub fn add_builtins(program: &mut Program) {
    let span = Span::at(FileId::MAX, 0, 0);
    for ty in ["ByteError", "ScalarError"] {
        program.types.push(TypeDecl {
            key: false,
            implements: vec![],
            constraints: vec![],
            type_params: vec![],
            unique: false,
            constructor: Some(span),
            name: Name {
                text: ty.into(),
                span,
            },
            public: false,
            mutable: false,
            span,
            fields: vec![Field {
                public: true,
                span,
                name: Name {
                    text: "Value".into(),
                    span,
                },
                ty: TypeRef { ty: Ty::Int, span },
                mutable: false,
            }],
            methods: vec![],
        });
    }
}
