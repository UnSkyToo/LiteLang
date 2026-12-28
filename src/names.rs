//! Snapshot-local names and references. Indices are private to one analysis.
use crate::{ast::*, diag::Diagnostic, workspace::Snapshot};
mod bind;
mod events;
pub use bind::bind;
pub use events::write;

#[derive(Debug, Clone)]
pub struct Symbol {
    pub name: String,
    pub kind: String,
    pub span: Span,
    pub public: bool,
    pub scope: Span,
    /// Full navigation spelling, including module and container(s).
    pub qualified: String,
    /// Body/whole declaration when present, otherwise the declaration name.
    pub extent: Span,
}
#[derive(Debug, Clone)]
pub struct Usage {
    pub name: String,
    pub span: Span,
    pub role: String,
    pub state: String,
    pub reason: String,
    pub definition: Option<usize>,
    pub builtin: Option<String>,
    /// Enclosing function or method symbol index.
    pub owner: Option<usize>,
    pub typed: bool,
}
#[derive(Debug, Clone)]
pub struct Scope {
    pub kind: String,
    pub span: Span,
    pub parent: Option<Span>,
}
#[derive(Debug, Clone)]
pub struct Import {
    pub path: String,
    pub alias: String,
    pub span: Span,
    pub state: String,
}
#[derive(Debug, Default, Clone)]
pub struct Index {
    pub symbols: Vec<Symbol>,
    pub uses: Vec<Usage>,
    pub scopes: Vec<Scope>,
    pub imports: Vec<Import>,
    pub diagnostics: Vec<Diagnostic>,
    pub truncated: bool,
}
impl Index {
    pub fn symbol_at(&self, at: Span) -> Option<usize> {
        self.symbols.iter().position(|d| d.span == at)
    }
    pub fn references(&self, id: usize) -> impl Iterator<Item = &Usage> {
        self.uses
            .iter()
            .filter(move |u| u.definition == Some(id) && u.state == "resolved")
    }
}
