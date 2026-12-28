//! Test-only lexer event stream. The parser never decides which tokens to emit.
use lite::ast::Span;
use lite::parser::lexer::{Lexer, Token, TokenKind};
use serde_json::Value;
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
        // Discard buffered data on failure. Dropping a BufWriter could retry a failed write.
        let _ = stdout.into_parts();
        result
    };
    match result {
        Ok(code) => ExitCode::from(code),
        Err(error) => {
            let _ = writeln!(io::stderr().lock(), "lexer-reference: {error}");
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
    let status = match str::from_utf8(&bytes) {
        Ok(source) => scan(source, out),
        Err(error) => {
            let start = error.valid_up_to();
            let end = error.error_len().map_or(bytes.len(), |n| start + n);
            source_error(out, "E0000", Span::new(start, end))
        }
    };
    status
        .and_then(|code| out.flush().map(|()| code))
        .map_err(|error| io::Error::other(format!("stdout: {error}")))
}

fn event(
    out: &mut impl Write,
    kind: &str,
    span: Span,
    field: Option<(&str, Value)>,
) -> io::Result<()> {
    write!(
        out,
        r#"{{"kind":"{kind}","start":{},"end":{}"#,
        span.start, span.end
    )?;
    if let Some((key, value)) = field {
        write!(out, r#","{key}":"#)?;
        serde_json::to_writer(&mut *out, &value)?;
    }
    writeln!(out, "}}")
}

fn source_error(out: &mut impl Write, code: &str, span: Span) -> io::Result<u8> {
    event(out, "Error", span, Some(("code", code.into())))?;
    Ok(1)
}

struct Hole<'s> {
    opening: Token<'s>,
    start: Span,
    braces: usize,
}

fn scan(source: &str, out: &mut impl Write) -> io::Result<u8> {
    let mut lexer = Lexer::new(source, 0);
    let mut text_mode = None;
    let mut holes: Vec<Hole<'_>> = Vec::new();
    loop {
        if let Some(opening) = text_mode.take() {
            let (text, span, delimiter) = match lexer.string_part(opening) {
                Ok(part) => part,
                Err(e) => return source_error(out, e.code, e.primary),
            };
            if span.start != span.end {
                event(out, "Text", span, Some(("value", text.into())))?;
            }
            if delimiter.text == "{" {
                event(out, "HoleStart", delimiter.span, None)?;
                holes.push(Hole {
                    opening,
                    start: delimiter.span,
                    braces: 0,
                });
            } else {
                event(out, "StringEnd", delimiter.span, None)?;
            }
            continue;
        }

        let token = match lexer.next_token() {
            Ok(token) => token,
            Err(e) => return source_error(out, e.code, e.primary),
        };
        use TokenKind::*;
        let (kind, value) = match token.kind {
            Eof => {
                if let Some(hole) = holes.last() {
                    return source_error(out, "E0003", hole.start);
                }
                event(out, "Eof", token.span, None)?;
                return Ok(0);
            }
            StringStart | InterpolatedStart => {
                // Each suspended string has exactly one open hole.
                if holes.len() == 64 {
                    return source_error(out, "E0006", token.span);
                }
                text_mode = Some(token);
                (
                    if token.kind == StringStart {
                        "StringStart"
                    } else {
                        "InterpolatedStart"
                    },
                    None,
                )
            }
            Symbol => {
                if let Some(hole) = holes.last_mut() {
                    match token.text {
                        "{" => hole.braces += 1,
                        "}" if hole.braces == 0 => {
                            text_mode = holes.pop().map(|hole| hole.opening);
                            event(out, "HoleEnd", token.span, None)?;
                            continue;
                        }
                        "}" => hole.braces -= 1,
                        _ => {}
                    }
                }
                ("Symbol", None)
            }
            Word => ("Word", None),
            Digits => ("Digits", None),
            Byte(b) => ("ByteLiteral", Some(u32::from(b))),
            Char(c) => ("CharLiteral", Some(u32::from(c))),
        };
        event(out, kind, token.span, value.map(|v| ("value", v.into())))?;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn events(input: &[u8], status: u8) -> Vec<Value> {
        let mut out = Vec::new();
        assert_eq!(run(input, &mut out).unwrap(), status);
        assert_eq!(out.last(), Some(&b'\n'));
        assert!(!out.contains(&b'\r'));
        str::from_utf8(&out)
            .unwrap()
            .lines()
            .map(|s| serde_json::from_str(s).unwrap())
            .collect()
    }

    #[test]
    fn emits_tokens_without_validating_a_program() {
        assert_eq!(
            events(b"x=42", 0),
            [
                json!({"kind":"Word","start":0,"end":1}),
                json!({"kind":"Symbol","start":1,"end":2}),
                json!({"kind":"Digits","start":2,"end":4}),
                json!({"kind":"Eof","start":4,"end":4}),
            ]
        );
        let result = events(
            r#"b'0'=>'中'?(999999999999999999999999999999)"#.as_bytes(),
            0,
        );
        assert_eq!(
            result[0],
            json!({"kind":"ByteLiteral","start":0,"end":4,"value":48})
        );
        assert_eq!(result[1], json!({"kind":"Symbol","start":4,"end":6}));
        assert_eq!(
            result[2],
            json!({"kind":"CharLiteral","start":6,"end":11,"value":20013})
        );
        assert_eq!(result[3]["end"], 12);
        assert_eq!(result[4]["end"], 13);
        assert_eq!(result[5]["kind"], "Digits");
    }

    #[test]
    fn v04_context_and_keywords_still_emit_word_tokens() {
        let result = events(b"interface key where borrow as Set ..", 0);
        assert_eq!(result.len(), 8);
        for token in &result[..6] {
            assert_eq!(token["kind"], "Word");
        }
        assert_eq!(result[6], json!({"kind":"Symbol","start":34,"end":36}));
    }

    #[test]
    fn adjacent_return_arrow_is_one_symbol_only_in_code() {
        let source = b"fn -> - > // ->\r\n\"->\" $\"->{fn() -> int}\"";
        let result = events(source, 0);
        let symbols: Vec<_> = result
            .iter()
            .filter(|e| e["kind"] == "Symbol")
            .map(|e| {
                let start = e["start"].as_u64().unwrap() as usize;
                let end = e["end"].as_u64().unwrap() as usize;
                str::from_utf8(&source[start..end]).unwrap()
            })
            .collect();
        assert_eq!(symbols, ["->", "-", ">", "(", ")", "->"]);
        assert_eq!(result[0]["kind"], "Word");
        assert_eq!(result.iter().filter(|e| e["value"] == "->").count(), 2);
    }

    #[test]
    fn longest_symbols_stop_at_trivia_and_between_generic_closers() {
        let source = b"?. ?? .. ^ : >> ? . . .";
        let result = events(source, 0);
        let symbols: Vec<_> = result
            .iter()
            .filter(|e| e["kind"] == "Symbol")
            .map(|e| {
                let start = e["start"].as_u64().unwrap() as usize;
                let end = e["end"].as_u64().unwrap() as usize;
                str::from_utf8(&source[start..end]).unwrap()
            })
            .collect();
        assert_eq!(
            symbols,
            ["?.", "??", "..", "^", ":", ">", ">", "?", ".", ".", "."]
        );
        assert_eq!(result.len(), symbols.len() + 1);
    }

    #[test]
    fn only_code_braces_affect_hole_depth() {
        let result = events("$\"a{{{ { '}' \"}\" //}\r\n} }\\0\\n}}\"".as_bytes(), 0);
        let kinds: Vec<_> = result.iter().map(|e| e["kind"].as_str().unwrap()).collect();
        assert_eq!(
            kinds,
            [
                "InterpolatedStart",
                "Text",
                "HoleStart",
                "Symbol",
                "CharLiteral",
                "StringStart",
                "Text",
                "StringEnd",
                "Symbol",
                "HoleEnd",
                "Text",
                "StringEnd",
                "Eof"
            ]
        );
        assert_eq!(result[1]["value"], "a{");
        assert_eq!(result[10]["value"], "\0\n}");
    }

    #[test]
    fn first_error_ends_the_stream_without_partial_text() {
        for (src, count, code, start, end) in [
            (&b"!\0\xf0\x9f"[..], 1, "E0000", 2, 4),
            (b"x\xe4\xb8 ", 1, "E0000", 1, 3),
            (br#"x "a\q""#, 3, "E0004", 4, 6),
            (br#"$"{x // }"#, 4, "E0003", 2, 3),
            (br#"$"{x""#, 5, "E0002", 4, 5),
            (br"b'\xA'", 1, "E0004", 2, 5),
            ("'👩‍💻'".as_bytes(), 1, "E0009", 0, 13),
            ("b'中'".as_bytes(), 1, "E0010", 2, 5),
        ] {
            let result = events(src, 1);
            assert_eq!(result.len(), count);
            assert_eq!(
                result[count - 1],
                json!({"kind":"Error","start":start,"end":end,"code":code})
            );
        }
    }

    #[test]
    fn string_depth_limit_precedes_emission() {
        let prefix = "$\"{".repeat(64);
        let valid = format!("{prefix}x{}", "}\"".repeat(64));
        assert_eq!(events(valid.as_bytes(), 0).len(), 64 * 4 + 2);
        for extra in ["\"", "$\""] {
            let result = events(format!("{prefix}{extra}").as_bytes(), 1);
            assert_eq!(result.len(), 129);
            assert_eq!(
                result[128],
                json!({"kind":"Error","code":"E0006","start":192,"end":192+extra.len()})
            );
        }
    }

    #[test]
    fn failed_flush_overrides_both_source_statuses() {
        struct Broken;
        impl Write for Broken {
            fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
                Ok(buf.len().min(2))
            }
            fn flush(&mut self) -> io::Result<()> {
                Err(io::ErrorKind::BrokenPipe.into())
            }
        }
        for src in [b"x", b"@"] {
            assert!(run(&src[..], &mut Broken).is_err());
        }
    }
}
