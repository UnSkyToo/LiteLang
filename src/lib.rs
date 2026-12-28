pub mod ast;
pub mod codegen;
pub mod diag;
pub mod facts;
pub mod graph;
pub mod mono;
pub mod parser;
pub mod project;
pub mod report;
pub mod sema;

use ast::{Program, Span};
use diag::Diagnostic;
use facts::Facts;
use graph::Dependencies;
use project::{Provider, Sources};

#[derive(Debug)]
pub enum ProjectError {
    Tool(String),
    Source(Sources, Vec<Diagnostic>),
}

#[derive(Debug)]
pub struct CheckedProgram {
    pub native: mono::Plan,
    pub program: Program,
    pub facts: Facts,
    pub deps: Dependencies,
    pub sources: Sources,
    pub roots: Vec<String>,
}

/// Keep the v0.1 in-memory interface free of implicit filesystem reads.
pub fn check(source: &str, no_gc: bool) -> Result<CheckedProgram, Vec<Diagnostic>> {
    struct NoFiles;
    impl Provider for NoFiles {
        fn sibling(&self, _: &str) -> std::io::Result<Vec<u8>> {
            Err(std::io::ErrorKind::NotFound.into())
        }
    }
    check_sources("main.lite", source.as_bytes(), &NoFiles, false, no_gc).map_err(|err| match err {
        ProjectError::Source(_, errors) => errors,
        ProjectError::Tool(message) => vec![Diagnostic::new("E9001", Span::default(), message)],
    })
}

pub fn check_sources(
    entry: &str,
    bytes: &[u8],
    provider: &dyn Provider,
    api: bool,
    no_gc: bool,
) -> Result<CheckedProgram, ProjectError> {
    if !entry.ends_with(".lite") {
        return Err(ProjectError::Tool("内存入口需要 .lite 文件名".into()));
    }
    let (sources, program) = project::load_sources(entry, bytes, provider, api)?;
    analyze(sources, program, no_gc)
}

pub fn check_project(entry: &str, api: bool, no_gc: bool) -> Result<CheckedProgram, ProjectError> {
    let (sources, program) = project::load(entry, api)?;
    analyze(sources, program, no_gc)
}

fn analyze(
    mut sources: Sources,
    program: Program,
    no_gc: bool,
) -> Result<CheckedProgram, ProjectError> {
    let mut errors = std::mem::take(&mut sources.diagnostics);
    let mut facts = match sema::check(&program) {
        Ok(facts) => facts,
        Err(semantic) => {
            let broken_entry = errors
                .iter()
                .any(|d| d.primary.file == 0 && d.code.starts_with("E00"));
            for failure in semantic {
                if failure.code == "E0102" && broken_entry && failure.primary == Span::default() {
                    continue;
                }
                if errors.iter().any(|earlier| {
                    earlier.primary.file == failure.primary.file
                        && earlier.code.starts_with("E06")
                        && failure.primary.start <= earlier.primary.end
                        && failure.primary.end >= earlier.primary.start
                }) {
                    continue;
                }
                errors.push(failure);
            }
            return Err(source_errors(sources, errors));
        }
    };
    if !errors.is_empty() || sources.truncated {
        return Err(source_errors(sources, errors));
    }
    let entries = graph::entry_points(&program);
    for f in &program.functions {
        if f.external {
            let effect = match f.name.text.as_str() {
                "std$io$RawRead" => "stdin",
                "std$io$RawWrite" | "std$io$RawFlush" => "stdout",
                "std$io$RawWriteErrorLine" => "stderr",
                "std$identity$RawNext" => continue,
                _ => unreachable!("resolver validates every private binding"),
            };
            facts.io.insert(f.name.text.clone(), vec![effect.into()]);
        }
    }
    let roots = entries
        .iter()
        .map(|(name, _)| name.clone())
        .collect::<Vec<_>>();
    let deps = Dependencies::from_roots(&facts, &roots);
    if no_gc {
        let errors = entries
            .iter()
            .filter_map(|(name, span)| deps.strict_error_for(name, *span))
            .collect::<Vec<_>>();
        if !errors.is_empty() {
            return Err(source_errors(sources, errors));
        }
    }
    let native = match mono::prepare(&program, &facts) {
        Ok(native) => native,
        Err(d) => return Err(source_errors(sources, vec![*d])),
    };
    Ok(CheckedProgram {
        native,
        program,
        facts,
        deps,
        sources,
        roots,
    })
}

fn source_errors(mut sources: Sources, mut errors: Vec<Diagnostic>) -> ProjectError {
    sources.sort(&mut errors);
    errors.dedup_by(|a, b| {
        a.primary == b.primary
            && a.code == b.code
            && a.message == b.message
            && a.related == b.related
    });
    let mut counts = vec![0; sources.files.len()];
    let mut total = 0;
    errors.retain(|error| {
        if let Some(n) = counts.get_mut(error.primary.file) {
            *n += 1;
            if *n > 100 {
                sources.truncated = true;
                return false;
            }
        }
        total += 1;
        if total > 500 {
            sources.truncated = true;
            return false;
        }
        true
    });
    ProjectError::Source(sources, errors)
}
