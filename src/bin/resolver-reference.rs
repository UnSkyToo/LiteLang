//! Test-only projection. No semantic inference or generated artifacts.
use lite::{
    names,
    workspace::{self, Overlay, Request},
};
use std::{env, io, process::ExitCode};

fn run() -> Result<u8, String> {
    let mut args = env::args().skip(1);
    let mut request = Request::default();
    let mut options = true;
    while let Some(a) = args.next() {
        match a.as_str(){
            "--" if options=>options=false,
            "--project" if options && request.entry.is_empty()=>{
                request.project=true;
                request.entry=args.next().ok_or("missing manifest")?;
            }
            "--target" if options&&request.target.is_none()=>request.target=Some(args.next().ok_or("missing target")?),
            "--all-targets" if options&&!request.all=>request.all=true,
            a if request.entry.is_empty() && (!options || !a.starts_with('-'))=>request.entry=a.to_string(),
            _=>return Err("usage: resolver-reference file.lite | --project path [--target name | --all-targets]".into())
        }
    }
    if request.entry.is_empty()
        || request.all && request.target.is_some()
        || !request.project && (request.target.is_some() || request.all)
    {
        return Err("invalid target selection".into());
    }
    let snapshot = workspace::snapshot(&request, &Overlay::new())?;
    let index = names::bind(&snapshot);
    let mut output = io::BufWriter::new(io::stdout().lock());
    let result = names::write(&mut output, &snapshot, &index);
    let _ = output.into_parts();
    result.map_err(|e| e.to_string())?;
    Ok(u8::from(!index.diagnostics.is_empty() || index.truncated))
}

fn main() -> ExitCode {
    match std::thread::Builder::new()
        .stack_size(8 * 1024 * 1024)
        .spawn(run)
        .expect("reference worker")
        .join()
        .expect("reference failed")
    {
        Ok(code) => ExitCode::from(code),
        Err(message) => {
            use std::io::Write;
            let _ = writeln!(io::stderr(), "resolver-reference: {message}");
            ExitCode::from(2)
        }
    }
}
