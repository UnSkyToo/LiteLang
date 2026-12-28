//! Preorder projection of the unlowered seed AST onto tests/v03_protocol/nodes-v3.txt.
mod declarations;
mod expressions;
mod positions;
mod statements;
mod types;

use lite::ast::*;
use lite::diag::{Diagnostic, Parsed};
use std::io::{Result, Write};

pub(super) fn emit(source: &str, parsed: &Parsed, out: &mut impl Write) -> Result<usize> {
    // The loader needs declarations to end at the last real token of a
    // possibly invalid UTF-8 prefix. In a complete UTF-8 snapshot, enclosing
    // events must also cover a missing child after trailing trivia at EOF.
    let eof = source.len();
    let at_eof = || parsed.diagnostics.iter().filter(|d| d.primary.start == eof);
    let mut eof_gap = None;
    if parsed.diagnostics.iter().any(|d| {
        (d.primary.start == eof && d.recovery == Some("error_node"))
            || d.skipped.is_some_and(|span| span.end == eof)
    }) {
        eof_gap = at_eof().find_map(|d| d.inserted.as_ref().map(|(at, _)| at.start));
    }
    let mut tree = Tree {
        source,
        eof_gap,
        diagnostics: &parsed.diagnostics,
        out,
        nodes: 0,
    };
    tree.file(&parsed.program)?;
    Ok(tree.nodes)
}

struct Tree<'a> {
    source: &'a str,
    eof_gap: Option<usize>,
    diagnostics: &'a [Diagnostic],
    out: &'a mut dyn Write,
    nodes: usize,
}

enum Property<'a> {
    Plain,
    Text(&'a str),
    Borrowed(&'a str),
    Op(&'static str),
    Passing(Mode),
    Environment(FnMode),
    Flags(&'a [(&'static str, bool)]),
    Decoded(&'a str),
    Scalar(u32),
    Boolean(bool),
    Code(&'static str),
}

use Property::*;

impl Tree<'_> {
    // The semantic AST keeps only named methods and arms with a pattern.
    // Merge discarded siblings back into their original source order, leaving
    // diagnostics inside a surviving child for that child's own projection.
    fn recovered_items<'a, T>(
        &self,
        after: usize,
        end: usize,
        items: &'a [T],
        span: fn(&T) -> Span,
    ) -> impl ExactSizeIterator<Item = std::result::Result<&'a T, Span>> + use<'a, T> {
        let end = self.end_with_gap(end);
        let mut gaps = Vec::new();
        for d in self.diagnostics {
            let Some(bad) = d.skipped else { continue };
            if d.code != "E0005" || bad.start < after || bad.end > end {
                continue;
            }
            let pos = items.partition_point(|item| span(item).start <= bad.start);
            if pos != 0 && span(&items[pos - 1]).end >= bad.end {
                continue;
            }
            gaps.push((pos, bad));
        }
        gaps.sort_unstable_by_key(|(_, bad)| bad.start);
        let mut gaps = gaps.into_iter().peekable();
        let mut next = 0;
        (0..items.len() + gaps.len()).map(move |_| {
            if let Some((_, bad)) = gaps.next_if(|(pos, _)| *pos == next) {
                Err(bad)
            } else {
                next += 1;
                Ok(&items[next - 1])
            }
        })
    }

    fn end_with_gap(&self, end: usize) -> usize {
        if self.eof_gap == Some(end) {
            self.source.len()
        } else {
            end
        }
    }

    // Emit each node before visiting its children, without retaining another tree.
    fn node(
        &mut self,
        role: &str,
        kind: &str,
        span: Span,
        children: usize,
        property: Property<'_>,
    ) -> Result<()> {
        let end = if children > 0 {
            self.end_with_gap(span.end)
        } else {
            span.end
        };
        let out = &mut self.out;
        write!(
            out,
            r#"{{"event":"Node","kind":"{kind}","role":"{role}","start":{},"end":{},"children":{children}"#,
            span.start, end
        )?;
        match property {
            Plain => {}
            Text(text) | Borrowed(text) => {
                if matches!(property, Borrowed(_)) {
                    out.write_all(br#","mode":"borrow""#)?;
                }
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
            Environment(mode) => {
                let text = match mode {
                    FnMode::Plain => "plain",
                    FnMode::Borrow => "borrow",
                    FnMode::BorrowMut => "borrow_mut",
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
        let end = self.end_with_gap(span.end);
        if let Some(d) = self.diagnostics.iter().find(|d| {
            d.recovery == Some("error_node") && (span.start..=end).contains(&d.primary.start)
        }) {
            let gap = Span::new(d.primary.start, d.primary.start);
            return self.node(role, kind, gap, 0, Code(d.code));
        }
        self.node(role, kind, span, 0, Code("E0005"))
    }
}
