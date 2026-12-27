pub mod ast;
pub mod codegen;
pub mod diag;
pub mod facts;
pub mod graph;
pub mod parser;
pub mod report;
pub mod sema;

use ast::Program;
use diag::Diagnostic;
use facts::Facts;
use graph::Dependencies;

pub struct CheckedProgram {
    pub program: Program,
    pub facts: Facts,
    pub deps: Dependencies,
}

/// The API query, checker and native compiler all use this entry point.
pub fn check(source: &str, no_gc: bool) -> Result<CheckedProgram, Vec<Diagnostic>> {
    let program = parser::parse(source)?;
    let facts = sema::check(&program)?;
    let deps = Dependencies::analyze(&facts);
    if no_gc {
        let entry = program
            .functions
            .iter()
            .find(|f| f.name.text == "Main")
            .expect("sema verifies the entry point");
        if let Some(error) = deps.strict_error(entry.name.span) {
            return Err(vec![error]);
        }
    }
    Ok(CheckedProgram {
        program,
        facts,
        deps,
    })
}
