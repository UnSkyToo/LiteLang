use crate::ast::{Span, Ty};
use std::collections::{BTreeMap, HashMap};

/// Keys are function names or Type.method. Edges are in source order.
#[derive(Debug, Default)]
pub struct Facts {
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
pub struct Dispatch {
    pub receiver: Ty,
    pub interface: String,
    pub method: String,
}
