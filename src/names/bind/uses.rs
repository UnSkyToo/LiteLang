use super::*;

/// Only declarations that can statically qualify a following segment. A call
/// result or an ordinary value never carries its type through this pass.
#[derive(Clone, Copy)]
pub(super) enum Base {
    Module(usize),
    Enum(usize),
    Option,
    InsertResult,
    Value,
    Blocked,
}

#[derive(Clone, Copy)]
enum Target {
    Declaration(usize),
    Builtin,
    Missing,
    Private(usize),
    Deferred,
    Blocked,
}

pub(super) fn builtin(name: &str) -> bool {
    matches!(
        name,
        "int"
            | "byte"
            | "bool"
            | "char"
            | "string"
            | "void"
            | "this"
            | "print"
            | "ByteError"
            | "ScalarError"
            | "StringBuilder"
            | "StringView"
            | "Shared"
            | "List"
            | "ListView"
            | "ListBuilder"
            | "Option"
            | "Some"
            | "None"
            | "Dictionary"
            | "DictionaryBuilder"
            | "Set"
            | "SetBuilder"
            | "KeyValuePair"
            | "InsertResult"
            | "Equatable"
            | "Key"
    )
}

fn constructor(name: &str) -> bool {
    matches!(
        name,
        "ByteError"
            | "ScalarError"
            | "StringBuilder"
            | "List"
            | "ListBuilder"
            | "Dictionary"
            | "Set"
            | "DictionaryBuilder"
            | "SetBuilder"
            | "KeyValuePair"
    )
}

impl Binder<'_, '_> {
    fn emit(&mut self, name: &Name, role: &str, target: Target) -> Base {
        let (state, reason, definition) = match target {
            Target::Declaration(id) => ("resolved", "", Some(id)),
            Target::Builtin => ("resolved", "", None),
            Target::Missing => ("missing", "not_found", None),
            Target::Private(id) => ("inaccessible", "private", Some(id)),
            Target::Blocked => ("error", "dependency_error", None),
            Target::Deferred => ("deferred", "receiver_type", None),
        };
        let kind = definition.map(|id| self.index.symbols[id].kind.as_str());
        let builtin = matches!(target, Target::Builtin);
        let role = match role {
            "base" => match kind {
                Some("alias") => "qualifier",
                Some("type" | "enum" | "interface" | "type_parameter") => "type",
                _ if builtin
                    && !matches!(name.text.as_str(), "this" | "Some" | "None" | "print") =>
                {
                    "type"
                }
                _ => "read",
            },
            "call" if kind == Some("type") || (builtin && constructor(&name.text)) => "construct",
            _ => role,
        };
        self.index.uses.push(Usage {
            name: name.text.clone(),
            span: name.span,
            role: role.into(),
            state: state.into(),
            reason: reason.into(),
            definition,
            builtin: builtin.then(|| name.text.clone()),
            owner: self.owner,
            typed: false,
        });
        match target {
            Target::Declaration(id) if kind == Some("alias") => Base::Module(id),
            Target::Declaration(id) if kind == Some("enum") => Base::Enum(id),
            Target::Builtin if name.text == "Option" => Base::Option,
            Target::Builtin if name.text == "InsertResult" => Base::InsertResult,
            Target::Missing | Target::Blocked | Target::Private(_) => Base::Blocked,
            _ => Base::Value,
        }
    }

    fn missing(&mut self, name: &Name, module: Option<&str>) -> Target {
        let d = match module {
            Some(m) => Diagnostic::new("E0604", name.span, format!("{m} 没有声明 {}", name.text)),
            None => Diagnostic::new("E0103", name.span, format!("找不到名称 {}", name.text)),
        };
        self.index.diagnostics.push(d);
        Target::Missing
    }

    pub(super) fn simple(&mut self, name: &Name, role: &str) -> Base {
        let text = name.text.as_str();
        let local = self.frames.iter().rev().find_map(|s| s.names.get(text));
        let target = if role == "variant" && matches!(text, "Ok" | "Err") {
            Target::Builtin
        } else if let Some(&id) = local
            .or_else(|| self.aliases.get(text))
            .or_else(|| self.tables.modules[self.module].heads.get(text))
        {
            Target::Declaration(id)
        } else if builtin(text) {
            Target::Builtin
        } else {
            self.missing(name, None)
        };
        self.emit(name, role, target)
    }

    fn exported(&mut self, alias: usize, name: &Name, role: &str) -> Target {
        let path = self.imported[&alias];
        let Some(module) = self.tables.modules.get(path) else {
            return Target::Blocked;
        };
        let Some(&id) = module.heads.get(name.text.as_str()) else {
            // A failed decode or a rejected declaration can hide an export.
            // Known declarations in intact parts are still usable.
            if module.incomplete {
                return Target::Blocked;
            }
            return self.missing(name, Some(path));
        };
        let d = &self.index.symbols[id];
        let constructing = matches!(role, "call" | "construct") && d.kind == "type";
        if path != self.module
            && (!d.public || (constructing && !self.tables.constructors.contains(&id)))
        {
            let message = if d.public {
                format!("{path} 中的 {} 未公开构造", name.text)
            } else {
                format!("{path} 中的 {} 未公开", name.text)
            };
            self.index.diagnostics.push(
                Diagnostic::new("E0604", name.span, message).related(d.span, "private_declaration"),
            );
            return Target::Private(id);
        }
        Target::Declaration(id)
    }

    pub(super) fn member(&mut self, base: Base, name: &Name, role: &str) -> Base {
        let (target, role) = match base {
            Base::Module(alias) => (self.exported(alias, name, role), role),
            Base::Enum(id) => {
                let target = self.tables.variants[&id]
                    .get(name.text.as_str())
                    .copied()
                    .map(Target::Declaration)
                    .unwrap_or_else(|| self.missing(name, None));
                (target, "variant")
            }
            Base::Option | Base::InsertResult => {
                let known = matches!(
                    (base, name.text.as_str()),
                    (Base::Option, "Some" | "None") | (Base::InsertResult, "Inserted" | "Existing")
                );
                (
                    if known {
                        Target::Builtin
                    } else {
                        self.missing(name, None)
                    },
                    "variant",
                )
            }
            Base::Blocked => (Target::Blocked, role),
            // These occur only in an explicit syntax path. A value cannot
            // qualify a module type or an enum pattern, even after inference.
            Base::Value if matches!(role, "type" | "variant" | "construct") => {
                (self.missing(name, None), role)
            }
            Base::Value => (Target::Deferred, role),
        };
        self.emit(name, role, target)
    }

    pub(super) fn path(&mut self, segments: &[Name], role: &str) {
        let Some((first, rest)) = segments.split_first() else {
            return;
        };
        if rest.is_empty() {
            self.simple(first, role);
            return;
        }
        let mut base = self.simple(
            first,
            if role == "variant" && rest.len() == 1 {
                "type"
            } else {
                "qualifier"
            },
        );
        for (i, name) in rest.iter().enumerate() {
            let last = i + 1 == rest.len();
            base = self.member(base, name, if last { role } else { "type" });
        }
    }
}
