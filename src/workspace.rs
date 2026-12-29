//! Frozen raw inputs for CLI, project builds, semantic queries and edits.
use crate::{ast::*, diag::Diagnostic};
use std::{collections::BTreeMap, path::PathBuf};

mod load;
pub use load::{BuildConfig, BuildOptions, Manifest, parse_manifest, snapshot};

#[derive(Clone, Debug, Default)]
pub struct Request {
    /// CLI file, std logical name or path to the explicitly supplied manifest.
    pub entry: String,
    pub project: bool,
    pub target: Option<String>,
    pub all: bool,
    pub no_gc: bool,
    pub api: bool,
}

#[derive(Clone, Debug)]
pub struct Input {
    pub path: String,
    pub module: String,
    pub targets: Vec<String>,
    pub bytes: Vec<u8>,
    pub text: String,
    pub tree: Program,
    pub fingerprint: String,
    pub embedded: bool,
    pub invalid: bool,
}

#[derive(Clone, Debug)]
pub struct Snapshot {
    pub request: Request,
    /// Canonical parent of the manifest or file.
    pub root: PathBuf,
    pub manifest: Option<Vec<u8>>,
    /// All manifest target names -> root modules. File mode: file.lite -> stem.
    pub targets: BTreeMap<String, String>,
    pub selected: Vec<String>,
    pub files: Vec<Input>,
    /// Selection, bytes, logical paths, membership, missing dependencies, identities.
    pub fingerprint: String,
    pub diagnostics: Vec<Diagnostic>,
    pub truncated: bool,
}

impl Snapshot {
    pub fn file(&self, path: &str) -> Option<FileId> {
        self.files.iter().position(|f| f.path == path)
    }
    pub fn location(&self, span: Span) -> serde_json::Value {
        serde_json::json!({"file":self.files.get(span.file).map_or("<builtin>",|f|f.path.as_str()), "start":span.start,"end":span.end})
    }
    pub fn text(&self, span: Span) -> &str {
        self.files
            .get(span.file)
            .and_then(|f| f.text.get(span.start..span.end))
            .unwrap_or("")
    }
}
pub type Overlay = BTreeMap<String, Vec<u8>>;
