//! Text and editor output project the same diagnostic records.
use crate::{CheckedProgram, ast::*, diag::Diagnostic, graph::Dependencies, project::Sources};
use serde_json::{Value, json};
use std::{collections::HashMap, fmt::Write};

// The single-file adapters can also receive raw, invalid UTF-8.
enum Files<'a> {
    Single(&'a str, &'a [u8]),
    Project(&'a Sources),
}

impl Files<'_> {
    fn source(&self, id: FileId) -> (&str, &[u8]) {
        match self {
            Self::Single(file, bytes) => (file, bytes),
            Self::Project(sources) => {
                let file = &sources.files[id];
                (&file.path, file.text.as_bytes())
            }
        }
    }

    fn location(&self, span: Span) -> Value {
        json!({ "file": self.source(span.file).0, "start": span.start, "end": span.end })
    }

    fn path_step(&self, name: &str, span: Span) -> Value {
        json!({"name": display_name(name), "site": self.location(span)})
    }

    fn diagnostic(&self, d: &Diagnostic) -> Value {
        let related = d
            .related
            .iter()
            .filter(|(span, _)| span.file != FileId::MAX)
            .map(|(span, reason)| {
                let mut item = self.location(*span);
                item["reason"] = json!(reason);
                item
            })
            .collect::<Vec<_>>();
        let suggestions = d
            .suggestions
            .iter()
            .map(|(action, effect)| json!({ "action": action, "effect": effect }))
            .collect::<Vec<_>>();
        let mut result = json!({
            "code": d.code, "severity": "error", "message": d.message,
            "primary": self.location(d.primary), "related": related, "suggestions": suggestions,
        });
        if !d.gc_path.is_empty() {
            result["gc_path"] = Value::Array(
                d.gc_path
                    .iter()
                    .map(|(name, span)| self.path_step(name, *span))
                    .collect(),
            );
        }
        if !d.missing_variants.is_empty() {
            result["missing_variants"] = json!(d.missing_variants);
        }
        if let Some(ty) = &d.expected_type {
            result["expected_type"] = json!(display_name(ty));
        }
        if let Some(ty) = &d.actual_type {
            result["actual_type"] = json!(display_name(ty));
        }
        if let Some(signature) = &d.callee_signature {
            result["callee_signature"] = json!(signature);
        }
        if !d.candidates.is_empty() {
            result["candidates"] = Value::Array(
                d.candidates
                    .iter()
                    .map(|(name, span)| self.path_step(name, *span))
                    .collect(),
            );
        }
        result
    }

    fn errors(&self, diagnostics: &[Diagnostic]) -> Value {
        let items = diagnostics
            .iter()
            .map(|d| self.diagnostic(d))
            .collect::<Vec<_>>();
        json!({"version": 1, "ok": false, "diagnostics": items})
    }

    fn text(&self, diagnostics: &[Diagnostic]) -> String {
        // Build a line index only for files actually referenced by a diagnostic.
        let mut indices = HashMap::new();
        let mut position = |span: Span| {
            let (file, source) = self.source(span.file);
            let starts = indices.entry(span.file).or_insert_with(|| {
                let mut starts = vec![0];
                starts.extend(
                    source
                        .iter()
                        .enumerate()
                        .filter_map(|(i, c)| (*c == b'\n').then_some(i + 1)),
                );
                starts
            });
            let at = span.start.min(source.len());
            let line = starts.partition_point(|&offset| offset <= at);
            let col = String::from_utf8_lossy(&source[starts[line - 1]..at])
                .chars()
                .count()
                + 1;
            format!("{file}:{line}:{col}")
        };
        let mut out = String::new();
        for d in diagnostics {
            writeln!(
                out,
                "{} error[{}] {}",
                position(d.primary),
                d.code,
                d.message
            )
            .unwrap();
            for (span, reason) in &d.related {
                if span.file != FileId::MAX {
                    writeln!(out, "  {} {reason}", position(*span)).unwrap();
                }
            }
            if let Some(signature) = &d.callee_signature {
                writeln!(out, "  {signature}").unwrap();
            }
            if let (Some(expected), Some(actual)) = (&d.expected_type, &d.actual_type)
                && d.code.starts_with("E08")
            {
                writeln!(
                    out,
                    "  错误类型 {}，预期 {}",
                    display_name(actual),
                    display_name(expected)
                )
                .unwrap();
            }
            for (name, span) in &d.candidates {
                writeln!(out, "  {} 候选 {}", position(*span), display_name(name)).unwrap();
            }
            for (action, effect) in &d.suggestions {
                writeln!(out, "  {action} — {effect}").unwrap();
            }
        }
        out
    }

    fn status(&self, deps: &Dependencies, roots: &[String]) -> Value {
        // Preserve a single witness path even for a library with multiple roots.
        let root = roots.iter().find(|r| deps.requires_gc(r));
        let path = root
            .into_iter()
            .flat_map(|r| deps.path(r))
            .map(|step| self.path_step(&step.name, step.span))
            .collect::<Vec<_>>();
        json!({
            "version": 1, "ok": true, "diagnostics": [],
            "requires_gc": root.is_some(), "gc_path": path, "io": deps.io_for(roots),
        })
    }
}

pub fn project_errors(sources: &Sources, diagnostics: &mut [Diagnostic]) -> Value {
    sources.sort(diagnostics);
    Files::Project(sources).errors(diagnostics)
}

pub fn project_text(sources: &Sources, diagnostics: &mut [Diagnostic]) -> String {
    sources.sort(diagnostics);
    Files::Project(sources).text(diagnostics)
}

pub fn project_status(checked: &CheckedProgram) -> Value {
    Files::Project(&checked.sources).status(&checked.deps, &checked.roots)
}

pub fn errors(file: &str, diagnostics: &[Diagnostic]) -> Value {
    Files::Single(file, &[]).errors(diagnostics)
}

pub fn text(file: &str, source: &[u8], diagnostics: &[Diagnostic]) -> String {
    Files::Single(file, source).text(diagnostics)
}

pub fn status(file: &str, deps: &Dependencies) -> Value {
    Files::Single(file, &[]).status(deps, &["Main".into()])
}

fn short(name: &Name) -> &str {
    name.text.rsplit('$').next().unwrap()
}

struct Api<'a> {
    files: Files<'a>,
    module: &'a str,
    deps: &'a Dependencies,
}

impl Api<'_> {
    fn signature(&self, function: &Function, owner: Option<&TypeDecl>) -> Value {
        let name = &function.name;
        let key = owner
            .map(|t| format!("{}.{}", t.name.text, name.text))
            .unwrap_or_else(|| name.text.clone());
        let params = function
            .params
            .iter()
            .map(|p| {
                let mode = match p.mode {
                    Mode::Read => "read",
                    Mode::Mut => "mut",
                    Mode::Move => "move",
                };
                json!({"name":p.name.text, "mode":mode, "type":p.ty.ty.to_string()})
            })
            .collect::<Vec<_>>();
        let mut result = json!({
            "name":short(name), "params":params, "return_type":function.ret.ty.to_string(),
            "module":self.module, "public":owner.map_or(function.public, |t| t.public),
            "definition":self.files.location(name.span),
            "throws":function.throws.as_ref().map(|t| t.ty.to_string()),
            "requires_gc":self.deps.requires_gc(&key), "io":self.deps.io(&key),
        });
        if owner.is_some() {
            result["receiver"] = json!(if function.mutable { "mut" } else { "read" });
        }
        result
    }

    fn describe(&self, program: &Program, roots: &[String], imports: &[Name]) -> Value {
        let mut out = self.files.status(self.deps, roots);
        out["module"] = json!(self.module);
        out["file"] = json!(self.files.source(0).0);
        if crate::project::standard(self.files.source(0).0).is_some() {
            out["stdlib_version"] = json!(env!("CARGO_PKG_VERSION"));
        }
        out["imports"] = Value::Array(
            imports
                .iter()
                .map(|i| json!({"module": i.text, "site": self.files.location(i.span)}))
                .collect(),
        );

        // Executables retain the original single-file API. Libraries export
        // only public declarations. Dependencies participate in both checks.
        let visible =
            |name: &Name, public: bool| name.span.file == 0 && (public || !program.allow_library);
        out["functions"] = Value::Array(
            program
                .functions
                .iter()
                .filter(|f| visible(&f.name, f.public) && !f.external)
                .map(|f| self.signature(f, None))
                .collect(),
        );
        out["types"] = Value::Array(
            program
                .types
                .iter()
                .filter(|t| visible(&t.name, t.public))
                .map(|t| self.type_decl(t))
                .collect(),
        );
        out["enums"] = Value::Array(
            program
                .enums
                .iter()
                .filter(|e| visible(&e.name, e.public))
                .map(|e| self.enum_decl(e))
                .collect(),
        );
        out
    }

    fn type_decl(&self, t: &TypeDecl) -> Value {
        let fields = t
            .fields
            .iter()
            .map(
                |f| json!({"name": f.name.text, "mutable": f.mutable, "type": f.ty.ty.to_string()}),
            )
            .collect::<Vec<_>>();
        let methods = t
            .methods
            .iter()
            .map(|f| self.signature(f, Some(t)))
            .collect::<Vec<_>>();
        json!({
            "name": short(&t.name), "module": self.module, "public": t.public,
            "definition": self.files.location(t.name.span),
            "mutable": t.mutable, "fields": fields, "methods": methods,
            "shared_only": t.fields.iter().any(|f| matches!(f.ty.ty, Ty::Shared(..)))
        })
    }

    fn enum_decl(&self, e: &EnumDecl) -> Value {
        let variants = e
            .variants
            .iter()
            .map(|v| {
                json!({
                    "name": v.name.text, "payload": v.payload.as_ref().map(|p| p.ty.to_string()),
                    "definition": self.files.location(v.name.span),
                })
            })
            .collect::<Vec<_>>();
        json!({
            "name": short(&e.name), "module": self.module, "public": e.public,
            "definition": self.files.location(e.name.span), "variants": variants,
        })
    }
}

pub fn project_api(checked: &CheckedProgram) -> Value {
    let root = &checked.sources.files[0];
    Api {
        files: Files::Project(&checked.sources),
        module: &root.module,
        deps: &checked.deps,
    }
    .describe(&checked.program, &checked.roots, &root.imports)
}

pub fn api(file: &str, program: &Program, deps: &Dependencies) -> Value {
    Api {
        files: Files::Single(file, &[]),
        module: file.strip_suffix(".lite").unwrap_or(file),
        deps,
    }
    .describe(program, &["Main".into()], &program.imports)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project::Source;

    #[test]
    fn standard_api_keeps_short_declarations_and_qualified_payloads() {
        let checked = crate::check_project("std.io", true, true).unwrap();
        let result = project_api(&checked);
        assert_eq!(result["stdlib_version"], env!("CARGO_PKG_VERSION"));
        assert_eq!(result["io"], json!(["stdin", "stdout", "stderr"]));
        assert_eq!(result["types"].as_array().unwrap().len(), 1);
        let input = result["enums"]
            .as_array()
            .unwrap()
            .iter()
            .find(|e| e["name"] == "InputError")
            .unwrap();
        let variant = &input["variants"][0];
        assert_eq!(variant["payload"], "io.ByteRange");
        let site = &variant["definition"];
        assert_eq!(site["file"], "std.io");
        let start = site["start"].as_u64().unwrap() as usize;
        let end = site["end"].as_u64().unwrap() as usize;
        assert_eq!(&checked.sources.files[0].text[start..end], "InvalidUtf8");
        assert!(!result.to_string().contains('$'));
    }

    #[test]
    fn diagnostics_sort_by_path_and_use_each_files_own_columns() {
        let source = |module: &str, text: &str| Source {
            module: module.into(),
            path: format!("{module}.lite"),
            text: text.into(),
            imports: vec![],
        };
        let sources = Sources {
            files: vec![source("root", "中\r\n  F"), source("api", "中文 Item")],
        };
        let call = Span::at(0, 7, 8);
        let variant = Span::at(1, 7, 11);
        let mut failure =
            Diagnostic::new("E0802", call, "不能直接传播").related(variant, "mapping_variant");
        failure.actual_type = Some("std$io$InputError".into());
        failure.expected_type = Some("api$Error".into());
        failure.candidates.push(("api$Error.Item".into(), variant));
        let mut diagnostics = [failure, Diagnostic::new("E0702", variant, "重复分支")];
        let result = project_errors(&sources, &mut diagnostics);
        let first = &result["diagnostics"][0];
        assert_eq!(first["primary"]["file"], "api.lite");
        assert!(first.get("candidates").is_none());
        let second = &result["diagnostics"][1];
        assert_eq!(second["primary"]["file"], "root.lite");
        assert_eq!(second["actual_type"], "io.InputError");
        assert_eq!(second["expected_type"], "api.Error");
        assert_eq!(second["candidates"][0]["site"], first["primary"]);
        let text = project_text(&sources, &mut diagnostics);
        assert!(text.starts_with("api.lite:1:4 error[E0702]"));
        assert!(text.contains("root.lite:2:3 error[E0802]"));
        assert!(text.contains("api.lite:1:4 候选 api.Error.Item"));
    }
}
