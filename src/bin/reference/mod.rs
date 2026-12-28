//! Preorder projection of the unlowered seed AST onto tests/v03_protocol/nodes.txt.
mod declarations;
mod expressions;
mod positions;
mod statements;
mod types;

use lite::ast::*;
use lite::diag::{Diagnostic, Parsed};
use std::io::{Result, Write};

pub(super) fn emit(source: &str, parsed: &Parsed, out: &mut impl Write) -> Result<usize> {
    let mut tree = Tree {
        source,
        diagnostics: &parsed.diagnostics,
        out,
        nodes: 0,
    };
    tree.file(&parsed.program)?;
    Ok(tree.nodes)
}

struct Tree<'a> {
    source: &'a str,
    diagnostics: &'a [Diagnostic],
    out: &'a mut dyn Write,
    nodes: usize,
}

enum Property<'a> {
    Plain,
    Text(&'a str),
    Op(&'static str),
    Passing(Mode),
    Flags(&'a [(&'static str, bool)]),
    Decoded(&'a str),
    Scalar(u32),
    Boolean(bool),
    Code(&'static str),
}

use Property::*;

impl Tree<'_> {
    // Emit each node before visiting its children, without retaining another tree.
    fn node(
        &mut self,
        role: &str,
        kind: &str,
        span: Span,
        children: usize,
        property: Property<'_>,
    ) -> Result<()> {
        let out = &mut self.out;
        write!(
            out,
            r#"{{"event":"Node","kind":"{kind}","role":"{role}","start":{},"end":{},"children":{children}"#,
            span.start, span.end
        )?;
        match property {
            Plain => {}
            Text(text) => {
                out.write_all(br#","text":"#)?;
                serde_json::to_writer(&mut *out, text)?;
            }
            Decoded(value) => {
                out.write_all(br#","value":"#)?;
                serde_json::to_writer(&mut *out, value)?;
            }
            Op(op) => write!(out, r#","op":"{op}""#)?,
            Code(code) => write!(out, r#","code":"{code}""#)?,
            Scalar(n) => write!(out, r#","value":{n}"#)?,
            Boolean(b) => write!(out, r#","value":{b}"#)?,
            Passing(mode) => {
                let text = match mode {
                    Mode::Read => "read",
                    Mode::Mut => "mut",
                    Mode::Move => "move",
                };
                write!(out, r#","mode":"{text}""#)?;
            }
            Flags(flags) => {
                let mut present = flags.iter().filter_map(|(flag, yes)| yes.then_some(flag));
                if let Some(first) = present.next() {
                    write!(out, r#","flags":["{first}""#)?;
                    for flag in present {
                        write!(out, r#","{flag}""#)?;
                    }
                    out.write_all(b"]")?;
                }
            }
        }
        writeln!(out, "}}")?;
        self.nodes += 1;
        Ok(())
    }

    fn name(&mut self, role: &str, name: &Name) -> Result<()> {
        self.node(role, "Name", name.span, 0, Text(&name.text))
    }

    fn error(&mut self, role: &str, kind: &str, span: Span) -> Result<()> {
        if let Some(d) = self.diagnostics.iter().find(|d| {
            d.skipped
                .is_some_and(|s| (s.start, s.end) == (span.start, span.end))
        }) {
            return self.node(role, kind, span, 0, Code(d.code));
        }
        // Grouping may have widened the Expr span, but a missing operand
        // still denotes the zero-width gap at the diagnostic's found token.
        if let Some(d) = self.diagnostics.iter().find(|d| {
            d.recovery == Some("error_node") && (span.start..=span.end).contains(&d.primary.start)
        }) {
            let gap = Span::new(d.primary.start, d.primary.start);
            return self.node(role, kind, gap, 0, Code(d.code));
        }
        self.node(role, kind, span, 0, Code("E0005"))
    }
}
