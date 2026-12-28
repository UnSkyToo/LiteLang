//! Bind the unmodified syntax trees. All indices below belong to the single
//! Index being built. The snapshot owns the spelling used by lookup tables.
mod positions;
#[cfg(test)]
mod tests;
mod uses;
mod walk;

use super::*;
use std::collections::{BTreeMap, BTreeSet};

type Names<'a> = BTreeMap<&'a str, usize>;

#[derive(Default)]
struct Module<'a> {
    heads: Names<'a>,
    incomplete: bool,
}

#[derive(Default)]
struct Tables<'a> {
    modules: BTreeMap<&'a str, Module<'a>>,
    declarations: BTreeMap<Span, usize>,
    variants: BTreeMap<usize, Names<'a>>,
    constructors: BTreeSet<usize>,
}

pub fn bind(snapshot: &Snapshot) -> Index {
    let mut index = Index {
        diagnostics: snapshot.diagnostics.clone(),
        truncated: snapshot.truncated,
        ..Index::default()
    };
    let mut tables = Tables::default();
    let skipped = crate::project::tokens::skipped(&snapshot.diagnostics);
    // Sort independently of FileId. Keep the IDs from the union snapshot even
    // when a file belongs to only one target.
    let mut files: Vec<_> = snapshot.files.iter().enumerate().collect();
    files.sort_by_key(|(_, f)| (&f.module, &f.path));
    for &(file, input) in &files {
        let scope = Span::at(file, 0, input.bytes.len());
        tables.collect(&mut index, scope, input);
    }
    for d in &snapshot.diagnostics {
        if (d.recovery.is_some() || d.code.starts_with("E00"))
            && let Some(f) = snapshot.files.get(d.primary.file)
        {
            tables
                .modules
                .get_mut(f.module.as_str())
                .unwrap()
                .incomplete = true;
        }
    }
    for (file, input) in files {
        let mut binder = Binder {
            index: &mut index,
            tables: &tables,
            module: &input.module,
            source: &input.text,
            skipped: &skipped,
            file: Span::at(file, 0, input.bytes.len()),
            aliases: Names::new(),
            imported: BTreeMap::new(),
            frames: vec![],
            owner: None,
        };
        binder.imports(&input.tree, snapshot.request.project);
        binder.declarations(&input.tree);
    }
    index
}

fn symbol(
    index: &mut Index,
    parent: &str,
    name: &Name,
    kind: &str,
    public: bool,
    scope: Span,
    extent: Span,
) -> usize {
    let id = index.symbols.len();
    index.symbols.push(Symbol {
        name: name.text.clone(),
        kind: kind.into(),
        span: name.span,
        public,
        scope,
        qualified: format!("{parent}.{}", name.text),
        extent,
    });
    id
}

fn conflict(index: &mut Index, id: usize, first: usize, code: &'static str) {
    let current = &index.symbols[id];
    let reason = match code {
        "E0602" => "重复导入或限定名冲突",
        "E1401" => "不能遮蔽外层绑定",
        _ => "重复声明",
    };
    index.diagnostics.push(
        Diagnostic::new(code, current.span, format!("{reason} {}", current.name))
            .related(index.symbols[first].span, "previous_declaration"),
    );
}

fn reserved(index: &mut Index, id: usize) -> bool {
    let d = &index.symbols[id];
    if !uses::builtin(&d.name) {
        return false;
    }
    index.diagnostics.push(Diagnostic::new(
        if d.kind == "alias" { "E0602" } else { "E0101" },
        d.span,
        format!("不能重定义内置名称 {}，请重命名", d.name),
    ));
    true
}

impl<'a> Tables<'a> {
    fn collect(&mut self, index: &mut Index, scope: Span, input: &'a crate::workspace::Input) {
        let module = self.modules.entry(&input.module).or_default();
        let tree = &input.tree;
        module.incomplete |= input.invalid || !tree.error_decls.is_empty();
        // The parser separates declaration kinds. Reunite them before choosing
        // the first legal definition, including fields interleaved with methods.
        let mut heads = vec![];
        for t in &tree.types {
            heads.push((&t.name, "type", t.public, t.span));
        }
        for e in &tree.enums {
            heads.push((&e.name, "enum", e.public, e.span));
        }
        for i in &tree.interfaces {
            heads.push((&i.name, "interface", i.public, i.span));
        }
        for f in &tree.functions {
            heads.push((&f.name, "function", f.public, f.span));
        }
        heads.sort_by_key(|(name, ..)| name.span.start);
        for (name, kind, public, extent) in heads {
            if name.text == "_" {
                continue;
            }
            let id = symbol(index, &input.module, name, kind, public, scope, extent);
            self.declarations.insert(name.span, id);
            if reserved(index, id) {
                continue;
            }
            if let Some(&first) = module.heads.get(name.text.as_str()) {
                conflict(index, id, first, "E0101");
            } else {
                module.heads.insert(&name.text, id);
            }
        }
        for t in &tree.types {
            if t.name.text == "_" {
                continue;
            }
            if t.constructor.is_some() {
                self.constructors.insert(self.declarations[&t.name.span]);
            }
            self.members(index, &t.name, t.span, &t.fields, &t.methods, false);
        }
        for i in &tree.interfaces {
            if i.name.text == "_" {
                continue;
            }
            self.members(index, &i.name, i.span, &[], &i.methods, true);
        }
        for e in &tree.enums {
            if e.name.text == "_" {
                continue;
            }
            let parent = self.declarations[&e.name.span];
            let full = index.symbols[parent].qualified.clone();
            let variants = self.variants.entry(parent).or_default();
            for v in &e.variants {
                if v.name.text == "_" {
                    continue;
                }
                let mut extent = v.name.span;
                if let Some(payload) = &v.payload {
                    extent.end = positions::closed(&input.text, payload.span, e.span.end, ")");
                }
                let id = symbol(index, &full, &v.name, "variant", true, e.span, extent);
                if let Some(&first) = variants.get(v.name.text.as_str()) {
                    conflict(index, id, first, "E0101");
                } else {
                    variants.insert(&v.name.text, id);
                }
            }
        }
    }

    fn members(
        &mut self,
        index: &mut Index,
        owner: &Name,
        scope: Span,
        fields: &[Field],
        methods: &[Function],
        interface: bool,
    ) {
        let full = index.symbols[self.declarations[&owner.span]]
            .qualified
            .clone();
        let mut members = vec![];
        for f in fields {
            members.push((&f.name, "field", f.public, f.span));
        }
        for m in methods {
            members.push((&m.name, "method", interface || m.public, m.span));
        }
        members.sort_by_key(|(name, ..)| name.span.start);
        let mut seen = Names::new();
        for (name, kind, public, extent) in members {
            if name.text == "_" {
                continue;
            }
            let id = symbol(index, &full, name, kind, public, scope, extent);
            self.declarations.insert(name.span, id);
            if let Some(&first) = seen.get(name.text.as_str()) {
                conflict(index, id, first, "E0101");
            } else {
                seen.insert(&name.text, id);
            }
        }
    }
}

struct Frame<'a> {
    span: Span,
    names: Names<'a>,
    // A type parameter environment is lexical but not a Scope event.
    block: bool,
}

struct Binder<'a, 'b> {
    index: &'b mut Index,
    tables: &'b Tables<'a>,
    module: &'a str,
    source: &'a str,
    skipped: &'b [Span],
    file: Span,
    aliases: Names<'a>,
    imported: BTreeMap<usize, &'a str>,
    frames: Vec<Frame<'a>>,
    owner: Option<usize>,
}

impl<'a> Binder<'a, '_> {
    fn imports(&mut self, tree: &'a Program, project: bool) {
        let mut paths = Names::new();
        for path in &tree.imports {
            let explicit = tree.aliases.get(&path.span);
            let spelling =
                explicit.map_or_else(|| path.text.rsplit('.').next().unwrap(), |n| &n.text);
            let alias = Name {
                text: spelling.into(),
                span: explicit.map_or_else(
                    || {
                        Span::at(
                            path.span.file,
                            path.span.end - spelling.len(),
                            path.span.end,
                        )
                    },
                    |n| n.span,
                ),
            };
            let state = if self.tables.modules.contains_key(path.text.as_str()) {
                "resolved"
            } else if !valid_path(&path.text, project) {
                "error"
            } else {
                "missing"
            };
            self.index.imports.push(Import {
                path: path.text.clone(),
                alias: alias.text.clone(),
                span: path.span,
                state: state.into(),
            });
            if spelling == "_" {
                continue;
            }
            let id = symbol(
                self.index,
                self.module,
                &alias,
                "alias",
                false,
                self.file,
                alias.span,
            );
            if reserved(self.index, id) {
                continue;
            }
            if let Some(&first) = self
                .aliases
                .get(spelling)
                .or_else(|| self.tables.modules[self.module].heads.get(spelling))
            {
                conflict(self.index, id, first, "E0602");
                continue;
            }
            if let Some(&first) = paths.get(path.text.as_str()) {
                conflict(self.index, id, first, "E0602");
            } else {
                paths.insert(&path.text, id);
            }
            self.aliases.insert(spelling, id);
            self.imported.insert(id, &path.text);
        }
    }

    fn push(&mut self, span: Span, kind: Option<&str>) {
        if let Some(kind) = kind {
            let parent = self.frames.iter().rev().find(|s| s.block).map(|s| s.span);
            self.index.scopes.push(Scope {
                kind: kind.into(),
                span,
                parent,
            });
        }
        self.frames.push(Frame {
            span,
            names: Names::new(),
            block: kind.is_some(),
        });
    }

    fn local(&mut self, name: &'a Name, kind: &str, parent: Option<usize>, extent: Span) {
        if name.text == "_" {
            return;
        }
        let scope = self.frames.last().unwrap().span;
        let full = parent.map_or_else(
            || self.module.to_owned(),
            |id| self.index.symbols[id].qualified.clone(),
        );
        let id = symbol(self.index, &full, name, kind, false, scope, extent);
        if reserved(self.index, id) {
            return;
        }
        if let Some(&first) = self.aliases.get(name.text.as_str()) {
            conflict(self.index, id, first, "E0602");
            return;
        }
        for (distance, frame) in self.frames.iter().rev().enumerate() {
            if let Some(&first) = frame.names.get(name.text.as_str()) {
                let code = if distance != 0 && frame.block {
                    "E1401"
                } else {
                    "E0101"
                };
                conflict(self.index, id, first, code);
                return;
            }
        }
        self.frames.last_mut().unwrap().names.insert(&name.text, id);
    }
}

// The loader reports E0601. The event also distinguishes an invalid path
// from a valid but absent module, without interpreting diagnostic prose.
fn valid_path(path: &str, project: bool) -> bool {
    let mut parts = path.split('.');
    if parts.next() == Some("std") || (!project && path.contains('.')) {
        return false;
    }
    path.split('.').all(|part| {
        part.as_bytes().first().is_some_and(u8::is_ascii_lowercase)
            && part
                .bytes()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'_')
    })
}
