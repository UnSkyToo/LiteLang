//! Validate signatures first so calls never depend on declaration order.
use crate::ast::*;
use crate::diag::Diagnostic;
use crate::facts::Facts;
use std::collections::HashMap;

mod body;
mod calls;
mod declarations;
mod expr;
mod flow;
use flow::{BlockId, Flow, Op, Slot};
#[cfg(test)]
mod tests;

pub fn check(program: &Program) -> Result<Facts, Vec<Diagnostic>> {
    let symbols = Symbols::collect(program)?;
    let mut facts = Facts::default();
    let mut errors = vec![];
    for f in &program.functions {
        Checker::function(&symbols, &mut facts, &mut errors, None, f);
    }
    for ty in &program.types {
        for method in &ty.methods {
            Checker::function(&symbols, &mut facts, &mut errors, Some(ty), method);
        }
    }
    if errors.is_empty() {
        Ok(facts)
    } else {
        errors.sort_by_key(|d| d.primary);
        Err(errors)
    }
}

#[derive(Default)]
struct Symbols<'a> {
    types: HashMap<&'a str, &'a TypeDecl>,
    functions: HashMap<&'a str, &'a Function>,
}

fn shared_only(t: &TypeDecl) -> bool {
    t.fields.iter().any(|f| matches!(f.ty.ty, Ty::Shared(..)))
}

fn reserved(name: &str) -> bool {
    matches!(
        name,
        "this" | "void" | "int" | "bool" | "string" | "print" | "Shared" | "StringBuilder"
    )
}

struct Checker<'a, 'out> {
    symbols: &'out Symbols<'a>,
    facts: &'out mut Facts,
    errors: &'out mut Vec<Diagnostic>,
    ret: &'a Ty,
    function_name: String,
    locals: Vec<Local>,
    scope: usize,
    flow: Flow,
    loans: Vec<Loan>,
}

struct Local {
    slot: Slot,
    name: Name,
    value: Value,
    rebind: bool,
    owned: bool,
}

struct Loan {
    local: usize,
    write: bool,
    span: Span,
}

#[derive(Clone)]
struct Value {
    ty: Ty,
    // First point denying writes along a path, including copied shared handles.
    readonly: Option<Span>,
    shared_path: bool,
    constant: Option<Constant>,
}

#[derive(Clone, Copy)]
enum Constant {
    Int(i32),
    Bool(bool),
}

impl Value {
    fn new(ty: Ty) -> Self {
        Self {
            shared_path: matches!(ty, Ty::Shared(..)),
            ty,
            readonly: None,
            constant: None,
        }
    }

    fn boolean(&self) -> Option<bool> {
        match self.constant {
            Some(Constant::Bool(v)) => Some(v),
            _ => None,
        }
    }
}

impl Checker<'_, '_> {
    fn error(&mut self, code: &'static str, span: Span, message: impl Into<String>) {
        self.errors.push(Diagnostic::new(code, span, message));
    }

    fn expect(&mut self, span: Span, expected: &Ty, value: &Value) {
        let actual = &value.ty;
        if actual == expected || matches!(actual, Ty::Error) || matches!(expected, Ty::Error) {
            return;
        }
        if let Ty::Shared(t, true) = expected
            && (actual == &Ty::Null || matches!(actual, Ty::Shared(s, false) if s == t))
        {
            return;
        }
        let code =
            if matches!(actual, Ty::Null | Ty::Shared(..)) || matches!(expected, Ty::Shared(..)) {
                "E0401"
            } else {
                "E0104"
            };
        self.error(code, span, format!("需要 {expected}，实际为 {actual}"));
    }
}
