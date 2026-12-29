//! Validate signatures first so calls never depend on declaration order.
use crate::ast::*;
use crate::diag::Diagnostic;
use crate::facts::Facts;
use std::collections::HashMap;

mod abilities;
mod body;
mod borrow;
mod callbacks;
mod calls;
mod control;
mod declarations;
mod expr;
mod failures;
mod flow;
mod generic;
mod interfaces;
mod lists;
mod option;
mod tables;
mod text;
use borrow::Loan;
use flow::{BlockId, Flow, Op, Slot};
#[cfg(test)]
mod tests;

pub fn check(program: &Program) -> Result<Facts, Vec<Diagnostic>> {
    let (facts, errors) = analyze(program);
    if errors.is_empty() {
        Ok(facts)
    } else {
        Err(errors)
    }
}

/// Keep trustworthy sub-results even when a sibling declaration is broken.
/// A caller that needs an executable must check the diagnostic list first.
pub(crate) fn analyze(program: &Program) -> (Facts, Vec<Diagnostic>) {
    analyze_loaded(program, &crate::project::Sources::default())
}

pub(crate) fn analyze_loaded<'a>(
    program: &'a Program,
    sources: &'a crate::project::Sources,
) -> (Facts, Vec<Diagnostic>) {
    let (mut symbols, mut errors) = match Symbols::collect(program) {
        Ok(table) => (table, vec![]),
        Err(errors) => (Symbols::index(program), errors),
    };
    let mut facts = Facts::default();
    symbols.sources = Some(sources);
    for f in &program.functions {
        symbols.scope(&f.type_params, &f.constraints, &f.borrowed);
        Checker::function(&symbols, &mut facts, &mut errors, None, f);
    }
    for ty in &program.types {
        for method in &ty.methods {
            symbols.method_scope(ty, method);
            Checker::function(&symbols, &mut facts, &mut errors, Some(ty), method);
        }
    }
    if !errors.is_empty() {
        // Some builtin families are chosen before their member name has
        // been checked. Never certify a misspelled operation on a failed
        // target. A bad argument still leaves the actual member available.
        for error in &errors {
            if matches!(error.code, "E0108" | "E1301" | "E1601") {
                facts.builtins.remove(&error.primary);
            }
        }
        failures::attach_signatures(program, &mut errors);
        errors.sort_by_key(|d| (d.primary, d.code));
    }
    (facts, errors)
}

#[derive(Default)]
struct Symbols<'a> {
    sources: Option<&'a crate::project::Sources>,
    modules: Option<&'a std::collections::BTreeMap<FileId, String>>,
    interfaces: HashMap<&'a str, &'a Interface>,
    params: Vec<&'a Name>,
    constraints: Vec<&'a Constraint>,
    borrowed: Vec<&'a Name>,
    enums: HashMap<&'a str, &'a EnumDecl>,
    types: HashMap<&'a str, &'a TypeDecl>,
    functions: HashMap<&'a str, &'a Function>,
}

pub use abilities::capabilities;

impl<'a> Symbols<'a> {
    fn scope(&mut self, params: &'a [Name], constraints: &'a [Constraint], borrowed: &'a [Name]) {
        self.params.clear();
        self.params.extend(params);
        self.constraints.clear();
        self.constraints.extend(constraints);
        self.borrowed.clear();
        self.borrowed.extend(borrowed);
    }

    fn method_scope(&mut self, owner: &'a TypeDecl, f: &'a Function) {
        self.scope(&owner.type_params, &owner.constraints, &f.borrowed);
        self.params.extend(&f.type_params);
        self.constraints.extend(&f.constraints);
    }
}

fn shared_only(t: &TypeDecl) -> bool {
    t.fields.iter().any(|f| matches!(f.ty.ty, Ty::Shared(..)))
}

fn reserved(name: &str) -> bool {
    matches!(
        name,
        "byte"
            | "char"
            | "StringView"
            | "ByteError"
            | "ScalarError"
            | "this"
            | "void"
            | "int"
            | "bool"
            | "string"
            | "print"
            | "Shared"
            | "StringBuilder"
            | "List"
            | "ListView"
            | "ListBuilder"
            | "Dictionary"
            | "Set"
            | "DictionaryBuilder"
            | "SetBuilder"
            | "KeyValuePair"
            | "InsertResult"
            | "Key"
            | "Equatable"
            | "Option"
            | "Some"
            | "None"
    )
}

struct Checker<'a, 'out> {
    symbols: &'out Symbols<'a>,
    facts: &'out mut Facts,
    errors: &'out mut Vec<Diagnostic>,
    function: &'a Function,
    yields: Vec<control::YieldTarget>,
    call_sites: HashMap<Span, Span>,
    function_name: String,
    locals: Vec<Local>,
    scope: usize,
    flow: Flow,
    loans: Vec<Loan>,
    loops: borrow::Loops,
    extra: Extra,
}

#[derive(Default)]
struct Extra {
    // Context-free argument types, scoped to this function.
    inferred: HashMap<Span, Ty>,
}

#[derive(Clone)]
struct Local {
    slot: Slot,
    name: Name,
    value: Value,
    rebind: bool,
    owned: bool,
}

#[derive(Clone)]
struct Value {
    ty: Ty,
    // First point denying writes along a path, including copied shared handles.
    readonly: Option<Span>,
    shared_path: bool,
    constant: Option<Constant>,
    origin: Option<ViewOrigin>,
}

// Live locals form a stack. On a join the deepest required prefix covers
// every source, including aliases of a binding outside the current scope.
#[derive(Clone, Copy)]
struct ViewOrigin {
    required: usize,
    source: Span,
    borrow: Span,
}

#[derive(Clone, PartialEq, Eq)]
enum Constant {
    Int(i32),
    Bool(bool),
    Text(std::rc::Rc<str>),
    // A successful slice has a known size even if its source is dynamic.
    ByteLength(i32),
    Count(i32),
    Present(bool),
}

impl Value {
    fn new(ty: Ty) -> Self {
        Self {
            shared_path: matches!(ty, Ty::Shared(..)),
            ty,
            readonly: None,
            constant: None,
            origin: None,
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
    fn same_module(&self, a: FileId, b: FileId) -> bool {
        a == b
            || self
                .symbols
                .modules
                .is_some_and(|m| m.get(&a).is_some_and(|name| m.get(&b) == Some(name)))
    }

    fn require_key(&mut self, ty: &Ty, site: Span) -> bool {
        self.symbols
            .require_capability(ty, site, "Key", self.errors)
    }

    fn error(&mut self, code: &'static str, span: Span, message: impl Into<String>) {
        self.errors.push(Diagnostic::new(code, span, message));
    }

    fn expect(&mut self, span: Span, expected: &Ty, value: &Value) {
        self.facts.expected.insert(span, expected.clone());
        let actual = &value.ty;
        if let (Ty::Function(wanted), Ty::Function(found)) = (expected, actual)
            && wanted.accepts(found)
        {
            return;
        }
        if expected == &Ty::Int && actual == &Ty::Byte {
            return;
        }
        if actual == expected || matches!(actual, Ty::Error) || matches!(expected, Ty::Error) {
            return;
        }
        if let Ty::Shared(t, true) = expected
            && (actual == &Ty::Null || matches!(actual, Ty::Shared(s, false) if s == t))
        {
            return;
        }
        let code = if matches!(actual, Ty::Option(_)) || matches!(expected, Ty::Option(_)) {
            "E1101"
        } else if matches!(actual, Ty::Null | Ty::Shared(..)) || matches!(expected, Ty::Shared(..))
        {
            "E0401"
        } else {
            "E0104"
        };
        self.facts.invalid_conversions.insert(span);
        self.errors.push(mismatch(code, span, expected, actual));
    }
}

fn mismatch(code: &'static str, span: Span, expected: &Ty, actual: &Ty) -> Diagnostic {
    let mut d = Diagnostic::new(code, span, format!("需要 {expected}，实际为 {actual}"));
    d.expected_type = Some(expected.to_string());
    d.actual_type = Some(actual.to_string());
    d
}
