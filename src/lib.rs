pub mod analysis;
pub mod ast;
#[path = "fix/fingerprint.rs"]
mod digest;
pub mod names;
pub mod query;
pub mod workspace;
pub fn fingerprint(bytes: &[u8]) -> Result<String, String> {
    digest::fingerprint(bytes)
}
pub mod codegen;
pub mod diag;
pub mod facts;
pub mod graph;
pub mod mono;
pub mod parser;
pub mod platform;
pub mod project;
pub mod report;
pub mod sema;
pub mod type_pool;

use ast::{EnumDecl, Field, FileId, Name, Ty, TypeDecl, TypeRef, Variant};
use ast::{Program, Span};
use diag::Diagnostic;
use facts::Facts;
use graph::Dependencies;
use project::{Provider, Sources};

/// These declarations have language-level identities. They are never supplied
/// by an import or resolved from a user's directory.
fn collections(program: &mut Program) {
    let span = Span::at(FileId::MAX, 0, 0);
    let name = |n: &str| Name {
        text: n.into(),
        span,
    };
    let arg = |n: &str| TypeRef {
        ty: Ty::Param(n.into()),
        span,
    };
    let field = |n: &str, t: &str| Field {
        public: true,
        mutable: false,
        span,
        name: name(n),
        ty: arg(t),
    };
    program.types.push(TypeDecl {
        name: name("KeyValuePair"),
        public: true,
        constructor: Some(span),
        key: false,
        mutable: false,
        unique: false,
        type_params: vec![name("K"), name("V")],
        constraints: vec![],
        implements: vec![],
        fields: vec![field("Key", "K"), field("Value", "V")],
        methods: vec![],
        span,
    });
    program.enums.push(EnumDecl {
        name: name("InsertResult"),
        public: true,
        key: false,
        type_params: vec![name("V")],
        constraints: vec![],
        variants: vec![
            Variant {
                name: name("Inserted"),
                payload: None,
            },
            Variant {
                name: name("Existing"),
                payload: Some(arg("V")),
            },
        ],
        span,
    });
}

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
    sources: Sources,
    program: Program,
    no_gc: bool,
) -> Result<CheckedProgram, ProjectError> {
    inspect(sources, program, no_gc, analysis::DiagnosticBudget::Cli).map_err(|failure| failure.0)
}

type FailedAnalysis = Box<(ProjectError, analysis::PartialProgram)>;

fn inspect(
    mut sources: Sources,
    mut program: Program,
    no_gc: bool,
    budget: analysis::DiagnosticBudget,
) -> Result<CheckedProgram, FailedAnalysis> {
    collections(&mut program);
    let mut errors = std::mem::take(&mut sources.diagnostics);
    let (mut facts, semantic) = sema::analyze_loaded(&program, &sources);
    let failed = |sources, errors, program, facts, native| {
        Box::new((
            source_errors(sources, errors, budget),
            analysis::PartialProgram {
                program,
                facts,
                native,
            },
        ))
    };
    if !semantic.is_empty() {
        let entry = &sources.files[sources.entry_file].module;
        let broken_entry = errors.iter().any(|d| {
            d.code.starts_with("E00")
                && sources
                    .files
                    .get(d.primary.file)
                    .is_some_and(|f| f.module == *entry)
        });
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
    }
    // Platform signatures are trusted only when loaded from the embedded
    // modules. Independent effects remain useful on a failed target.
    for f in &program.functions {
        if f.name.text == "Main" && !f.params.is_empty() {
            facts
                .effects
                .entry("Main".into())
                .or_default()
                .push("env.args".into());
        }
        if f.external {
            if platform::binding(f).is_some() {
                if let Some(effect) = platform::effect(&f.name.text) {
                    facts
                        .effects
                        .entry(f.name.text.clone())
                        .or_default()
                        .push(effect.to_owned());
                }
                continue;
            }
            let effect = match f.name.text.as_str() {
                "std$io$RawRead" => "stdin",
                "std$io$RawWrite" | "std$io$RawFlush" => "stdout",
                "std$io$RawWriteErrorLine" => "stderr",
                "std$identity$RawNext" => continue,
                _ => {
                    // The resolver may already have rejected the declaration
                    // in an untrusted source. Keep its precise explanation.
                    if !errors
                        .iter()
                        .any(|d| d.code == "E0604" && d.primary == f.name.span)
                    {
                        errors.push(Diagnostic::new("E0604", f.name.span, "未授权的平台入口"));
                    }
                    continue;
                }
            };
            facts.io.insert(f.name.text.clone(), vec![effect.into()]);
        }
    }
    let mut sites = facts.dispatch.iter().collect::<Vec<_>>();
    sites.sort_unstable_by_key(|(site, _)| **site);
    for (site, dispatch) in sites {
        let owners = program
            .functions
            .iter()
            .chain(facts.lambdas.values())
            .map(|f| (&f.span, f.name.text.clone()))
            .chain(program.types.iter().flat_map(|t| {
                t.methods
                    .iter()
                    .map(move |m| (&m.span, format!("{}.{}", t.name.text, m.name.text)))
            }));
        if let Some((_, name)) = owners
            .into_iter()
            .filter(|(s, _)| s.file == site.file && s.start <= site.start && site.end <= s.end)
            .min_by_key(|(s, _)| s.end - s.start)
        {
            facts.conditional.entry(name).or_default().push(format!(
                "{}.{}",
                ast::display_name(&dispatch.interface),
                dispatch.method
            ));
        }
    }
    if !errors.is_empty() || sources.truncated {
        // Growth is a property of the open call graph. Check it even when
        // a separate body failed, without specializing an invalid program.
        if let Err(d) = mono::check_growth(&program, &facts) {
            errors.push(*d);
        }
        return Err(failed(sources, errors, program, facts, None));
    }
    let entries = graph::entry_points(&program);
    let roots = entries
        .iter()
        .map(|(name, _)| name.clone())
        .collect::<Vec<_>>();
    let mut deps = Dependencies::from_roots(&facts, &roots);
    let native = match mono::prepare(&program, &facts) {
        Ok(native) => native,
        Err(d) => return Err(failed(sources, vec![*d], program, facts, None)),
    };
    deps.include_instances(&native);
    if no_gc {
        let errors = entries
            .iter()
            .filter_map(|(name, span)| deps.strict_error_for(name, *span))
            .collect::<Vec<_>>();
        if !errors.is_empty() {
            return Err(failed(sources, errors, program, facts, Some(native)));
        }
    }
    Ok(CheckedProgram {
        native,
        program,
        facts,
        deps,
        sources,
        roots,
    })
}

fn source_errors(
    mut sources: Sources,
    mut errors: Vec<Diagnostic>,
    budget: analysis::DiagnosticBudget,
) -> ProjectError {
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
            if *n > 100 && matches!(budget, analysis::DiagnosticBudget::Cli) {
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
