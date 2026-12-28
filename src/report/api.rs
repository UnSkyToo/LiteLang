//! File queries preserve the executable view. Module queries always describe
//! the public surface, with roots limited to that module's exports.
use super::*;
use crate::sema::capabilities;

#[cfg(test)]
mod tests;

pub fn project_api(checked: &CheckedProgram) -> Value {
    let root = &checked.sources.files[0];
    Api {
        files: Files::Project(&checked.sources),
        module: &root.module,
        program: &checked.program,
        deps: &checked.deps,
        members: vec![0],
        public_only: checked.program.allow_library,
    }
    .describe(Some(&checked.roots))
}

pub fn module_api(checked: &CheckedProgram, module: &str) -> Value {
    let files = &checked.sources.files;
    let mut members = (0..files.len())
        .filter(|&id| files[id].module == module)
        .collect::<Vec<_>>();
    members.sort_by_key(|&id| &files[id].path);
    Api {
        files: Files::Project(&checked.sources),
        module,
        program: &checked.program,
        deps: &checked.deps,
        members,
        public_only: true,
    }
    .describe(None)
}

pub fn api(file: &str, program: &Program, deps: &Dependencies) -> Value {
    let roots = crate::graph::entry_points(program)
        .into_iter()
        .map(|(name, _)| name)
        .collect::<Vec<_>>();
    Api {
        files: Files::Single(file, &[]),
        module: file.strip_suffix(".lite").unwrap_or(file),
        program,
        deps,
        members: vec![0],
        public_only: program.allow_library,
    }
    .describe(Some(&roots))
}

fn short(name: &Name) -> &str {
    name.text.rsplit('$').next().unwrap()
}

fn type_parameters(params: &[Name], borrowed: &[Name]) -> Value {
    Value::Array(
        params
            .iter()
            .map(|p| {
                let kind = if borrowed.iter().any(|b| b.text == p.text) {
                    "borrow"
                } else {
                    "value"
                };
                json!({"name": p.text, "constraint": kind})
            })
            .collect(),
    )
}

fn interface_names(items: &[InterfaceRef]) -> Vec<String> {
    items
        .iter()
        .map(|bound| {
            let mut name = display_name(&bound.name.text);
            if !bound.args.is_empty() {
                name.push('<');
                for (i, arg) in bound.args.iter().enumerate() {
                    if i > 0 {
                        name.push_str(", ");
                    }
                    write!(name, "{}", arg.ty).unwrap();
                }
                name.push('>');
            }
            name
        })
        .collect()
}

fn constraints(clauses: &[Constraint]) -> Value {
    Value::Array(
        clauses
            .iter()
            .map(|c| json!({"parameter": c.parameter.text, "bounds": interface_names(&c.bounds)}))
            .collect(),
    )
}

fn mode_name(mode: Mode) -> &'static str {
    match mode {
        Mode::Read => "read",
        Mode::Mut => "mut",
        Mode::Move => "move",
    }
}

// Keep the display spelling in the v1 type fields. Clients need not parse
// that spelling to tell an environment loan from a writable argument.
fn describe_function_type(item: &mut Value, field: &str, ty: &Ty) {
    let Ty::Function(signature) = ty else { return };
    let mode = match signature.mode {
        FnMode::Plain => "fn",
        FnMode::Borrow => "borrow fn",
        FnMode::BorrowMut => "borrow mut fn",
    };
    let params = signature
        .params
        .iter()
        .map(|(mode, ty)| {
            let mut param = json!({"mode": mode_name(*mode), "type":ty.to_string()});
            describe_function_type(&mut param, "function_type", ty);
            param
        })
        .collect::<Vec<_>>();
    let mut result = json!({
        "mode": mode, "params": params, "return_type": signature.ret.to_string(),
        "throws":signature.throws.as_ref().map(ToString::to_string)
    });
    describe_function_type(&mut result, "return_function_type", &signature.ret);
    item[field] = result;
}

struct Api<'a> {
    files: Files<'a>,
    module: &'a str,
    program: &'a Program,
    deps: &'a Dependencies,
    members: Vec<FileId>,
    public_only: bool,
}

impl Api<'_> {
    fn declarations<'p, T>(
        &self,
        items: &'p [T],
        header: impl Fn(&T) -> (&Name, bool),
    ) -> Vec<&'p T> {
        let mut visible = items
            .iter()
            .filter(|item| {
                let (name, public) = header(item);
                (public || !self.public_only) && self.members.contains(&name.span.file)
            })
            .collect::<Vec<_>>();
        visible.sort_by_key(|item| self.position(header(item).0.span));
        visible
    }

    fn position(&self, span: Span) -> (&str, usize) {
        (self.files.source(span.file).0, span.start)
    }

    fn describe(&self, file_roots: Option<&[String]>) -> Value {
        let p = self.program;
        let functions = self.declarations(&p.functions, |f| (&f.name, f.public));
        let types = self.declarations(&p.types, |t| (&t.name, t.public));
        let enums = self.declarations(&p.enums, |e| (&e.name, e.public));
        let interfaces = self.declarations(&p.interfaces, |i| (&i.name, i.public));
        let mut out = if let Some(roots) = file_roots {
            self.files.status(self.deps, roots)
        } else {
            let mut exports = functions
                .iter()
                .filter(|f| !f.external)
                .map(|f| (f.name.span, f.name.text.clone()))
                .collect::<Vec<_>>();
            for t in &types {
                for m in t.methods.iter().filter(|m| m.public) {
                    exports.push((m.name.span, format!("{}.{}", t.name.text, m.name.text)));
                }
            }
            exports.sort_by_key(|(span, _)| self.position(*span));
            let roots = exports
                .into_iter()
                .map(|(_, name)| name)
                .collect::<Vec<_>>();
            self.files.status(self.deps, &roots)
        };
        out["module"] = json!(self.module);
        let paths = self
            .members
            .iter()
            .map(|&id| self.files.source(id).0)
            .collect::<Vec<_>>();
        if let [path] = paths.as_slice() {
            out["file"] = json!(path);
            if crate::project::standard(path).is_some() {
                out["stdlib_version"] = json!(env!("CARGO_PKG_VERSION"));
            }
        }
        out["files"] = json!(paths);
        out["imports"] = Value::Array(
            self.members
                .iter()
                .flat_map(|&id| match &self.files {
                    Files::Single(..) => &p.imports,
                    Files::Project(sources) => &sources.files[id].imports,
                    Files::Snapshot(s) => &s.files[id].tree.imports,
                })
                .map(|import| {
                    let mut item =
                        json!({"module": import.text, "site": self.files.location(import.span)});
                    if let Some(alias) = p.aliases.get(&import.span) {
                        item["alias"] = json!(alias.text);
                        item["alias_site"] = self.files.location(alias.span);
                    }
                    item
                })
                .collect(),
        );
        out["functions"] = Value::Array(
            functions
                .into_iter()
                .filter(|f| !f.external)
                .map(|f| self.signature(f, None))
                .collect(),
        );
        out["types"] = Value::Array(types.into_iter().map(|t| self.type_decl(t)).collect());
        out["enums"] = Value::Array(enums.into_iter().map(|e| self.enum_decl(e)).collect());
        out["interfaces"] =
            Value::Array(interfaces.into_iter().map(|i| self.interface(i)).collect());
        out
    }

    fn signature(&self, function: &Function, owner: Option<(&Name, bool)>) -> Value {
        let name = &function.name;
        let key = owner
            .map(|(t, _)| format!("{}.{}", t.text, name.text))
            .unwrap_or_else(|| name.text.clone());
        let params = function
            .params
            .iter()
            .map(|p| {
                let mut item = json!({"name":p.name.text, "mode":mode_name(p.mode), "type":p.ty.ty.to_string()});
                describe_function_type(&mut item, "function_type", &p.ty.ty);
                item
            })
            .collect::<Vec<_>>();
        let conditional = self
            .deps
            .conditional(&key)
            .iter()
            .map(|n| display_name(n))
            .collect::<Vec<_>>();
        let mut result = json!({
            "name":short(name), "params":params, "return_type":function.ret.ty.to_string(),
            "module":self.module, "public":function.public && owner.is_none_or(|(_, public)| public),
            "type_parameters":type_parameters(&function.type_params, &function.borrowed),
            "constraints":constraints(&function.constraints),
            "definition":self.files.location(name.span),
            "throws":function.throws.as_ref().map(|t| t.ty.to_string()),
            "requires_gc":self.deps.requires_gc(&key), "io":self.deps.io(&key),
            "effects":self.deps.effects(&key), "conditional_effects":conditional,
        });
        if owner.is_some() {
            result["receiver"] = json!(if function.mutable { "mut" } else { "read" });
        }
        describe_function_type(&mut result, "return_function_type", &function.ret.ty);
        result
    }

    fn interface(&self, i: &Interface) -> Value {
        let methods = i
            .methods
            .iter()
            .map(|m| {
                let mut contract = self.signature(m, Some((&i.name, i.public)));
                // The interface has no body. A concrete implementation supplies its effects.
                contract["conditional_effects"] =
                    json!([format!("{}.{}", display_name(&i.name.text), m.name.text)]);
                contract
            })
            .collect::<Vec<_>>();
        json!({
            "name": short(&i.name), "module": self.module, "public": i.public,
            "type_parameters": type_parameters(&i.type_params, &[]),
            "constraints": constraints(&i.constraints),
            "definition": self.files.location(i.name.span), "methods": methods,
        })
    }

    fn type_decl(&self, t: &TypeDecl) -> Value {
        let fields = t
            .fields
            .iter()
            .filter(|f| !self.public_only || f.public)
            .map(|f| {
                json!({"name": f.name.text, "mutable": f.mutable, "type": f.ty.ty.to_string(),
                "public": t.public && f.public, "definition": self.files.location(f.name.span)})
            })
            .collect::<Vec<_>>();
        let methods = t
            .methods
            .iter()
            .filter(|f| !self.public_only || f.public)
            .map(|f| self.signature(f, Some((&t.name, t.public))))
            .collect::<Vec<_>>();
        let mut result = json!({
            "name": short(&t.name), "module": self.module, "public": t.public,
            "type_parameters": type_parameters(&t.type_params, &[]),
            "constraints": constraints(&t.constraints), "implements": interface_names(&t.implements),
            "unique": t.unique, "constructible": t.public && t.constructor.is_some(),
            "definition": self.files.location(t.name.span),
            "mutable": t.mutable, "fields": fields, "methods": methods,
            "shared_only": t.fields.iter().any(|f| matches!(f.ty.ty, Ty::Shared(..)))
        });
        self.abilities(&mut result, &t.name, &t.type_params, &t.constraints);
        result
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
        let mut result = json!({
            "name": short(&e.name), "module": self.module, "public": e.public,
            "type_parameters": type_parameters(&e.type_params, &[]),
            "constraints": constraints(&e.constraints),
            "definition": self.files.location(e.name.span), "variants": variants,
        });
        self.abilities(&mut result, &e.name, &e.type_params, &e.constraints);
        result
    }

    fn abilities(&self, out: &mut Value, name: &Name, params: &[Name], bounds: &[Constraint]) {
        // Equality is a conjunction over the stored fields and payloads. Ask
        // sema which arguments must support it, including through private or
        // nested types. Key declarations already prove their bounds in sema.
        let mut required = vec![];
        let (eq, key) = if params.is_empty() {
            capabilities(self.program, &Ty::Named(name.text.clone()))
        } else {
            let mut args = vec![Ty::Int; params.len()];
            let test = |args: &[Ty]| {
                capabilities(self.program, &Ty::Generic(name.text.clone(), args.to_vec()))
            };
            let possible = test(&args);
            if possible.0 && !possible.1 {
                for (i, p) in params.iter().enumerate() {
                    if bounds.iter().any(|c| {
                        c.parameter.text == p.text
                            && c.bounds
                                .iter()
                                .any(|b| matches!(b.text.as_str(), "Key" | "Equatable"))
                    }) {
                        continue;
                    }
                    args[i] = Ty::Param(p.text.clone());
                    if !test(&args).0 {
                        required.push(&p.text);
                    }
                    args[i] = Ty::Int;
                }
            }
            possible
        };
        out["equatable"] = json!(eq && required.is_empty());
        out["equatable_if"] = json!(required);
        out["key"] = json!(key);
    }
}
