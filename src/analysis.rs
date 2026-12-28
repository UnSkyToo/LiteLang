//! A referenceable index can survive source failures; only successful targets
//! are allowed to enter code generation.
use crate::ProjectError;
use crate::{
    CheckedProgram,
    diag::Diagnostic,
    names::Index,
    workspace::{Overlay, Request, Snapshot},
};
use std::collections::BTreeMap;

#[derive(Default, Debug, Clone)]
pub struct Query {
    pub kind: String,
    pub file: Option<String>,
    pub offset: Option<usize>,
    pub symbol: Option<String>,
    pub name: Option<String>,
    pub intent: Option<String>,
    pub level: Option<String>,
    pub max_bytes: Option<usize>,
    pub cursor: Option<String>,
    pub to: Option<String>,
    pub patch: Option<String>,
    pub apply: bool,
    pub plan_id: Option<String>,
    pub allow_public: bool,
}

#[derive(Debug)]
pub struct Analysis {
    pub snapshot: Snapshot,
    pub index: Index,
    /// Successful targets only.
    pub checked: BTreeMap<String, CheckedProgram>,
    pub diagnostics: Vec<Diagnostic>,
    pub truncated: bool,
}

/// Read one immutable project graph, then lower one closure at a time. The
/// file indices of the union remain stable, including across failed targets.
pub fn analyze(request: &Request, overlay: &Overlay) -> Result<Analysis, String> {
    let snapshot = crate::workspace::snapshot(request, overlay)?;
    let mut index = crate::names::bind(&snapshot);
    let mut checked = BTreeMap::new();
    let mut diagnostics = Vec::new();
    let mut truncated = snapshot.truncated || index.truncated;
    for target in &snapshot.selected {
        let (sources, program) = crate::project::assemble(&snapshot, target);
        match crate::analyze(sources, program, request.no_gc) {
            Ok(program) => {
                complete(&mut index, &program);
                checked.insert(target.clone(), program);
            }
            Err(ProjectError::Source(sources, errors)) => {
                truncated |= sources.truncated;
                diagnostics.extend(errors);
            }
            Err(ProjectError::Tool(message)) => return Err(message),
        }
    }
    let mut seen = std::collections::BTreeSet::new();
    diagnostics.retain(|d| seen.insert((d.primary, d.code, d.message.clone(), d.related.clone())));
    let mut result = Analysis {
        snapshot,
        index,
        checked,
        diagnostics,
        truncated,
    };
    let sources = result.sources();
    sources.sort(&mut result.diagnostics);
    if result.diagnostics.len() > 500 {
        result.diagnostics.truncate(500);
        result.truncated = true;
    }
    Ok(result)
}

/// Only the Rust type phase can discharge receiver-dependent uses. The
/// independent resolver always serializes the earlier, unmodified Index.
fn complete(index: &mut Index, checked: &CheckedProgram) {
    let definitions = index
        .symbols
        .iter()
        .enumerate()
        .map(|(i, s)| (s.span, i))
        .collect::<std::collections::HashMap<_, _>>();
    for u in &mut index.uses {
        if u.state != "deferred" {
            continue;
        }
        if let Some(id) = checked
            .facts
            .resolved
            .get(&u.span)
            .and_then(|s| definitions.get(s))
        {
            u.definition = Some(*id);
            u.state = "resolved".into();
            u.reason.clear();
            u.typed = true;
        } else if let Some(builtin) = checked.facts.builtins.get(&u.span) {
            u.state = "resolved".into();
            u.builtin = Some(builtin.clone());
            u.reason.clear();
            u.typed = true;
        }
    }
}

impl Analysis {
    pub fn ok(&self) -> bool {
        self.diagnostics.is_empty() && !self.truncated
    }
    pub fn diagnostics_json(&self) -> serde_json::Value {
        crate::report::project_errors(&self.sources(), &mut self.diagnostics.clone())["diagnostics"]
            .clone()
    }
    pub fn sources(&self) -> crate::project::Sources {
        crate::project::Sources {
            files: self
                .snapshot
                .files
                .iter()
                .map(|f| crate::project::Source {
                    path: f.path.clone(),
                    module: f.module.clone(),
                    text: f.text.clone(),
                    imports: f.tree.imports.clone(),
                })
                .collect(),
            truncated: self.truncated,
            ..Default::default()
        }
    }
}
