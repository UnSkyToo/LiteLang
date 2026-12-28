use crate::ast::Span;

#[derive(Clone, Debug)]
pub struct Diagnostic {
    pub expected: Vec<String>,
    pub found: Option<String>,
    pub recovery: Option<&'static str>,
    pub inserted: Option<(Span, String)>,
    pub skipped: Option<Span>,
    pub missing_fields: Vec<String>,
    pub paths: Vec<(String, String, Span)>,
    pub fixes: Vec<Fix>,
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
            expected: vec![],
            found: None,
            recovery: None,
            inserted: None,
            skipped: None,
            missing_fields: vec![],
            paths: vec![],
            fixes: vec![],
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

    /// Machine-readable evidence, independent of the localized message.
    pub fn related_site(&self, reason: &str) -> Option<Span> {
        self.related
            .iter()
            .find(|(_, role)| role == reason)
            .map(|(span, _)| *span)
    }

    pub fn suggest(mut self, action: impl Into<String>, effect: impl Into<String>) -> Self {
        self.suggestions.push((action.into(), effect.into()));
        self
    }
}

#[derive(Clone, Debug)]
pub struct Fix {
    pub title: String,
    pub applicability: &'static str,
    pub effects: Vec<String>,
    pub edits: Vec<(Span, String)>,
}

#[derive(Debug, Default)]
pub struct Parsed {
    pub program: crate::ast::Program,
    pub diagnostics: Vec<Diagnostic>,
    pub truncated: bool,
    pub stopped: bool,
}
