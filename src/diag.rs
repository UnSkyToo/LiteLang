use crate::ast::Span;

#[derive(Clone, Debug)]
pub struct Diagnostic {
    pub code: &'static str,
    pub message: String,
    pub primary: Span,
    pub related: Vec<(Span, String)>,
    pub suggestions: Vec<(String, String)>,
    pub gc_path: Vec<(String, Span)>,
    pub missing_variants: Vec<String>,
    pub expected_type: Option<String>,
    pub actual_type: Option<String>,
    pub candidates: Vec<(String, Span)>,
    pub callee_signature: Option<String>,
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
            missing_variants: vec![],
            expected_type: None,
            actual_type: None,
            candidates: vec![],
            callee_signature: None,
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
