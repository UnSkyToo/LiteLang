use crate::ast::Span;

#[derive(Clone, Debug)]
pub struct Diagnostic {
    pub code: &'static str,
    pub message: String,
    pub primary: Span,
    pub related: Vec<(Span, String)>,
    pub suggestions: Vec<(String, String)>,
    pub gc_path: Vec<(String, Span)>,
}

impl Diagnostic {
    pub fn new(code: &'static str, primary: Span, message: impl Into<String>) -> Self {
        Self {
            code,
            primary,
            message: message.into(),
            related: vec![],
            suggestions: vec![],
            gc_path: vec![],
        }
    }

    pub fn related(mut self, span: Span, reason: impl Into<String>) -> Self {
        self.related.push((span, reason.into()));
        self
    }

    pub fn suggest(mut self, action: impl Into<String>, effect: impl Into<String>) -> Self {
        self.suggestions.push((action.into(), effect.into()));
        self
    }
}
