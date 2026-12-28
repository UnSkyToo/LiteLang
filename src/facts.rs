use crate::ast::{Function, Mode, Name, Span, Ty};
use std::collections::{BTreeMap, HashMap, HashSet};

/// Keys are function names or Type.method. Edges are in source order.
#[derive(Debug, Default)]
pub struct Facts {
    /// Context at a value use, before checking conversion. Never overwrites types.
    pub expected: HashMap<Span, Ty>,
    pub locals: HashMap<Span, Ty>,
    pub contracts: HashMap<Span, Vec<Span>>,
    pub invalid_calls: HashSet<Span>,
    /// A diagnostic budget bounds the report, not conversion validity.
    pub invalid_conversions: HashSet<Span>,
    pub receiver_modes: HashMap<Span, Mode>,
    pub owner_arity: HashMap<Span, usize>,
    /// Taking an address keeps code but does not by itself add an execution edge.
    pub function_values: HashMap<Span, String>,
    pub lambdas: HashMap<Span, Function>,
    pub captures: HashMap<Span, Vec<Capture>>,
    pub indirect: HashSet<Span>,
    pub accesses: Vec<Access>,
    pub cleanups: Vec<Cleanup>,
    /// A result is transferred only when evaluation can reach its terminator.
    pub reachable_exits: HashSet<Span>,
    pub blocks: usize,
    pub resolved: HashMap<Span, Span>,
    pub builtins: HashMap<Span, String>,
    pub effects: BTreeMap<String, Vec<String>>,
    pub conditional: BTreeMap<String, Vec<String>>,
    /// A constrained method call kept open until concrete instantiation.
    pub dispatch: HashMap<Span, Dispatch>,
    /// Lowered table type -> concrete KeyValuePair type.
    pub table_pairs: HashMap<Ty, Ty>,
    /// User call site -> ordered concrete or symbolic arguments. Method calls
    /// use their receiver's type arguments. Values are substituted by mono.
    pub type_args: HashMap<Span, Vec<Ty>>,
    /// Every expression with a value, including void calls, receivers, and lvalues.
    /// Excludes the syntactic callee itself and the static string in string.From.
    pub types: HashMap<Span, Ty>,
    /// Separate error type keyed by the inner Call span. types stores its success type.
    pub throws: HashMap<Span, Ty>,
    /// Direct stream effects. Graph propagation is independent of GC.
    pub io: BTreeMap<String, Vec<String>>,
    pub calls: BTreeMap<String, Vec<(String, Span)>>,
    /// Direct GC uses per function, e.g. ("shared Node", expr.span).
    pub shared: BTreeMap<String, Vec<(String, Span)>>,
}

#[derive(Debug, Clone)]
pub struct Access {
    pub site: Span,
    pub definition: Span,
    pub action: &'static str,
    pub path: String,
    pub related: Option<Span>,
}

#[derive(Debug, Clone)]
pub struct Cleanup {
    pub site: Span,
    pub definition: Span,
    pub exit: &'static str,
    pub action: &'static str,
}

#[derive(Debug, Clone)]
pub struct Capture {
    pub name: Name,
    pub definition: Span,
    pub mode: Mode,
    pub ty: Ty,
}

pub fn lambda_name(site: Span) -> String {
    format!("$lambda${}${}", site.file, site.start)
}

#[derive(Debug, Clone)]
pub struct Dispatch {
    pub receiver: Ty,
    pub interface: String,
    pub method: String,
}
