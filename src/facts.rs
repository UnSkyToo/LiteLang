use crate::ast::{Span, Ty};
use std::collections::{BTreeMap, HashMap};

/// Keys are function names or Type.method. Edges are in source order.
#[derive(Debug, Default)]
pub struct Facts {
    /// Every expression with a value, including void calls, receivers, and lvalues.
    /// Excludes the syntactic callee itself and the static string in string.From.
    pub types: HashMap<Span, Ty>,
    pub calls: BTreeMap<String, Vec<(String, Span)>>,
    /// Direct GC uses per function, e.g. ("shared Node", expr.span).
    pub shared: BTreeMap<String, Vec<(String, Span)>>,
}
