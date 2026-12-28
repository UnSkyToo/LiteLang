//! A referenceable index can survive source failures; only successful targets
//! are allowed to enter code generation.
use crate::ProjectError;
use crate::{
    CheckedProgram,
    ast::{Program, Span},
    diag::Diagnostic,
    facts::Facts,
    names::Index,
    workspace::{Overlay, Request, Snapshot},
};
use std::collections::BTreeMap;

#[derive(Copy, Clone)]
pub(crate) enum DiagnosticBudget {
    Cli,
    Events,
}

#[derive(Default, Debug, Clone)]
pub struct Query {
    pub json_version: Option<u8>,
    pub span: Option<(usize, usize)>,
    pub why: bool,
    pub diagnostic: Option<String>,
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

/// Partial evidence cannot be passed to build or to an edit authorizer.
#[derive(Debug)]
pub struct PartialProgram {
    pub program: Program,
    pub facts: Facts,
    /// A failed no-GC proof can still explain its concrete dependency path.
    pub native: Option<crate::mono::Plan>,
}

#[derive(Debug)]
pub struct Analysis {
    pub snapshot: Snapshot,
    pub index: Index,
    /// Successful targets only.
    pub checked: BTreeMap<String, CheckedProgram>,
    pub partial: BTreeMap<String, PartialProgram>,
    pub types: crate::type_pool::TypePool,
    pub target_diagnostics: BTreeMap<String, Vec<Diagnostic>>,
    pub diagnostics: Vec<Diagnostic>,
    pub truncated: bool,
}

/// Read one immutable project graph, then lower one closure at a time. The
/// file indices of the union remain stable, including across failed targets.
pub fn analyze(request: &Request, overlay: &Overlay) -> Result<Analysis, String> {
    analyze_with_budget(request, overlay, DiagnosticBudget::Cli)
}

/// The test wire protocol uses a 500-diagnostic stream budget. Public
/// commands additionally limit reports to 100 diagnostics from each file.
/// Parsing retains its independent file-local recovery limit in either mode.
pub fn analyze_events(request: &Request, overlay: &Overlay) -> Result<Analysis, String> {
    analyze_with_budget(request, overlay, DiagnosticBudget::Events)
}

fn analyze_with_budget(
    request: &Request,
    overlay: &Overlay,
    budget: DiagnosticBudget,
) -> Result<Analysis, String> {
    let snapshot = crate::workspace::snapshot(request, overlay)?;
    let index = crate::names::bind(&snapshot);
    let mut checked = BTreeMap::new();
    let mut partial = BTreeMap::new();
    let mut target_diagnostics = BTreeMap::new();
    let mut types = crate::type_pool::TypePool::default();
    let mut diagnostics = Vec::new();
    let mut truncated = snapshot.truncated || index.truncated;
    for target in &snapshot.selected {
        let (sources, program) = crate::project::assemble(&snapshot, target);
        match crate::inspect(sources, program, request.no_gc, budget) {
            Ok(program) => {
                types.record(
                    target,
                    &program.program,
                    &program.facts,
                    Some(&program.native),
                );
                target_diagnostics.insert(target.clone(), vec![]);
                checked.insert(target.clone(), program);
            }
            Err(failure) => {
                let (error, evidence) = *failure;
                match error {
                    ProjectError::Tool(message) => return Err(message),
                    ProjectError::Source(sources, errors) => {
                        truncated |= sources.truncated;
                        diagnostics.extend(errors.iter().cloned());
                        target_diagnostics.insert(target.clone(), errors);
                        types.record(
                            target,
                            &evidence.program,
                            &evidence.facts,
                            evidence.native.as_ref(),
                        );
                        partial.insert(target.clone(), evidence);
                    }
                }
            }
        }
    }
    let mut seen = std::collections::BTreeSet::new();
    diagnostics.retain(|d| seen.insert((d.primary, d.code, d.message.clone(), d.related.clone())));
    let mut result = Analysis {
        snapshot,
        index,
        checked,
        partial,
        target_diagnostics,
        types,
        diagnostics,
        truncated,
    };
    result.complete();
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
fn binding(facts: &Facts, site: Span) -> Option<(Vec<Span>, Option<&str>)> {
    if let Some(contracts) = facts.contracts.get(&site).filter(|items| !items.is_empty()) {
        let mut sites = contracts.clone();
        sites.sort_unstable();
        sites.dedup();
        return Some((sites, None));
    }
    if let Some(definition) = facts.resolved.get(&site) {
        return Some((vec![*definition], None));
    }
    facts
        .builtins
        .get(&site)
        .map(|name| (vec![], Some(name.as_str())))
}

impl Analysis {
    pub fn evidence(&self, target: &str) -> Option<(&Program, &Facts)> {
        self.checked
            .get(target)
            .map(|p| (&p.program, &p.facts))
            .or_else(|| self.partial.get(target).map(|p| (&p.program, &p.facts)))
    }

    fn complete(&mut self) {
        let definitions = self
            .index
            .symbols
            .iter()
            .enumerate()
            .map(|(i, s)| (s.span, i))
            .collect::<std::collections::HashMap<_, _>>();
        let mut output = Vec::with_capacity(self.index.uses.len());
        for mut u in std::mem::take(&mut self.index.uses) {
            if u.state != "deferred" {
                output.push(u);
                continue;
            }
            // The unqualified v1 index can advertise only a consensus among all
            // selected targets containing this file. v2 can inspect each separately.
            let mut variants = self.snapshot.files[u.span.file]
                .targets
                .iter()
                .map(|target| {
                    self.evidence(target)
                        .and_then(|(_, facts)| binding(facts, u.span))
                });
            let Some(Some(candidate)) = variants.next() else {
                output.push(u);
                continue;
            };
            if variants.any(|other| other.as_ref() != Some(&candidate))
                || candidate.0.iter().any(|s| !definitions.contains_key(s))
            {
                output.push(u);
                continue;
            }
            u.state = "resolved".into();
            u.reason.clear();
            u.typed = true;
            if let Some(builtin) = candidate.1 {
                u.builtin = Some(builtin.to_owned());
                output.push(u);
            } else {
                for site in candidate.0 {
                    u.definition = Some(definitions[&site]);
                    output.push(u.clone());
                }
            }
        }
        self.index.uses = output;
    }

    pub fn ok(&self) -> bool {
        self.partial.is_empty() && self.diagnostics.is_empty() && !self.truncated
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
