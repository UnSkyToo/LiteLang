//! Rust test oracle. Reads exactly the same source snapshot as the CLI.
mod checker;

use lite::{
    analysis,
    workspace::{Overlay, Request},
};
use std::{
    env,
    io::{self, Write},
    process::ExitCode,
};

const USAGE: &str = "usage: checker-reference (file.lite [--library] | --project manifest [--target name | --all-targets]) [--no-gc] [--count-only]";

fn options(mut args: impl Iterator<Item = String>) -> Result<(Request, bool), String> {
    let mut request = Request::default();
    let mut flags = true;
    let mut count = false;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--" if flags => flags = false,
            "--count-only" if flags && !count => count = true,
            "--no-gc" if flags && !request.no_gc => request.no_gc = true,
            "--library" if flags && !request.api => request.api = true,
            "--all-targets" if flags && !request.all => request.all = true,
            "--target" if flags && request.target.is_none() => {
                request.target = Some(args.next().filter(|s| !s.is_empty()).ok_or(USAGE)?);
            }
            "--project" if flags && request.entry.is_empty() => {
                request.project = true;
                request.entry = args.next().filter(|s| !s.is_empty()).ok_or(USAGE)?;
            }
            _ if request.entry.is_empty()
                && !arg.is_empty()
                && (!flags || !arg.starts_with('-')) =>
            {
                request.entry = arg
            }
            _ => return Err(USAGE.into()),
        }
    }
    if request.entry.is_empty()
        || request.project && request.api
        || request.all && request.target.is_some()
        || !request.project && (request.all || request.target.is_some())
    {
        return Err(USAGE.into());
    }
    Ok((request, count))
}

fn run() -> Result<u8, String> {
    let (request, count) = options(env::args().skip(1))?;
    let result = analysis::analyze_events(&request, &Overlay::new())?;
    let mut out = io::BufWriter::new(io::stdout().lock());
    let code = checker::write(&result, count, &mut out);
    let _ = out.into_parts();
    code.map_err(|e| e.to_string())
}

fn main() -> ExitCode {
    let result = std::thread::Builder::new()
        .stack_size(16 * 1024 * 1024)
        .spawn(run)
        .map_err(|e| e.to_string())
        .and_then(|worker| worker.join().map_err(|_| "analysis failed".to_owned()))
        .and_then(|r| r);
    match result {
        Ok(code) => ExitCode::from(code),
        Err(message) => {
            let _ = writeln!(io::stderr(), "checker-reference: {message}");
            ExitCode::from(2)
        }
    }
}
