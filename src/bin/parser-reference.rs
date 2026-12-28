//! Single-file parser oracle. Never load imports or run name resolution or checking.
mod reference;
#[cfg(test)]
#[path = "reference/tests.rs"]
mod tests;

use lite::ast::Span;
use lite::diag::Diagnostic;
use serde_json::{Value, json};
use std::io::{self, BufWriter, IsTerminal, Read, Write};
use std::process::ExitCode;

const INPUT_LIMIT: u64 = 64 * 1024 * 1024;

fn main() -> ExitCode {
    let stdin = io::stdin().lock();
    let result = if stdin.is_terminal() {
        Err(io::Error::other("redirect stdin from a file or pipe"))
    } else {
        let mut stdout = BufWriter::new(io::stdout().lock());
        let result = run(stdin, &mut stdout);
        // A failed write may have emitted a prefix. Do not retry it on drop.
        let _ = stdout.into_parts();
        result
    };
    match result {
        Ok(code) => ExitCode::from(code),
        Err(error) => {
            let _ = writeln!(io::stderr().lock(), "parser-reference: {error}");
            ExitCode::from(2)
        }
    }
}

fn run(input: impl Read, out: &mut impl Write) -> io::Result<u8> {
    let mut bytes = Vec::new();
    input
        .take(INPUT_LIMIT + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| io::Error::other(format!("stdin: {error}")))?;
    if bytes.len() as u64 > INPUT_LIMIT {
        return Err(io::Error::other(format!("input limit {INPUT_LIMIT}")));
    }
    events(&bytes, out)
        .and_then(|code| out.flush().map(|()| code))
        .map_err(|error| io::Error::other(format!("stdout: {error}")))
}

fn events(bytes: &[u8], out: &mut impl Write) -> io::Result<u8> {
    let (nodes, errors, truncated) = match str::from_utf8(bytes) {
        Ok(source) => {
            let mut parsed = lite::parser::recover(source, 0);
            let nodes = reference::emit(source, &parsed, out)?;
            parsed
                .diagnostics
                .sort_by_key(|d| (d.primary.start, d.code, d.primary.end));
            for d in &parsed.diagnostics {
                writeln!(out, "{}", diagnostic(d))?;
            }
            (nodes, parsed.diagnostics.len(), parsed.truncated)
        }
        Err(error) => {
            let start = error.valid_up_to();
            let end = error.error_len().map_or(bytes.len(), |n| start + n);
            writeln!(
                out,
                "{}",
                json!({"event":"Diagnostic","code":"E0000",
                "start":start,"end":end,"recovery":"stop"})
            )?;
            (0, 1, false)
        }
    };
    let failed = errors != 0 || truncated;
    writeln!(
        out,
        "{}",
        json!({
            "event":"Summary","version":3,"status":if failed {"error"} else {"ok"},
            "bytes":bytes.len(),"nodes":nodes,"errors":errors,"truncated":truncated
        })
    )?;
    Ok(u8::from(failed))
}

fn range(span: Span) -> Value {
    json!({"start":span.start, "end":span.end})
}

fn diagnostic(d: &Diagnostic) -> Value {
    let mut value = range(d.primary);
    value["event"] = "Diagnostic".into();
    value["code"] = d.code.into();
    let recovery = d.recovery.unwrap_or("stop");
    value["recovery"] = recovery.into();
    if recovery == "stop" {
        return value;
    }
    if !d.expected.is_empty() {
        value["expected"] = json!(d.expected);
    }
    if let Some(found) = &d.found {
        value["found"] = json!(found);
    }
    if let Some((at, text)) = &d.inserted {
        value["inserted"] = range(*at);
        value["inserted"]["text"] = json!(text);
    }
    if let Some(skipped) = d.skipped {
        value["skipped"] = range(skipped);
    }
    // The CLI also records the insertion point as a related location.
    let related: Vec<_> = d
        .related
        .iter()
        .filter(|(_, reason)| reason != "insertion")
        .map(|(span, reason)| json!({"start":span.start,"end":span.end,"reason":reason}))
        .collect();
    if !related.is_empty() {
        value["related"] = related.into();
    }
    value
}
