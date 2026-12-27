pub mod ast;
pub mod codegen;
pub mod diag;
pub mod facts;
pub mod graph;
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
    sources: Sources,
    program: Program,
    no_gc: bool,
) -> Result<CheckedProgram, ProjectError> {
    let mut facts = match sema::check(&program) {
        Ok(facts) => facts,
        Err(mut errors) => {
            sources.sort(&mut errors);
            return Err(ProjectError::Source(sources, errors));
        }
    };
    let mut entries = vec![];
    for f in &program.functions {
        if f.external {
            let effect = match f.name.text.as_str() {
                "std$io$RawRead" => "stdin",
                "std$io$RawWrite" | "std$io$RawFlush" => "stdout",
                "std$io$RawWriteErrorLine" => "stderr",
                _ => unreachable!("resolver validates every private binding"),
            };
            facts.io.insert(f.name.text.clone(), vec![effect.into()]);
        }
        if f.name.span.file == 0 && (f.name.text == "Main" || (program.allow_library && f.public)) {
            entries.push((f.name.text.clone(), f.name.span));
        }
    }
    if program.allow_library {
        for ty in program
            .types
            .iter()
            .filter(|ty| ty.public && ty.name.span.file == 0)
        {
            for method in &ty.methods {
                entries.push((
                    format!("{}.{}", ty.name.text, method.name.text),
                    method.name.span,
                ));
            }
        }
        entries.sort_by_key(|(_, span)| *span);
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
            return Err(ProjectError::Source(sources, errors));
        }
    }
    Ok(CheckedProgram {
        program,
        facts,
        deps,
        sources,
        roots,
    })
}
