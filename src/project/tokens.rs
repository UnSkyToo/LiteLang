//! Nested types have no individual spans. Re-read their original tokens, but
//! leave discarded syntax out of both name binding and diagnostic lookup.
use crate::{
    ast::Span,
    diag::Diagnostic,
    parser::lexer::{Lexer, Token, TokenKind},
};

pub(crate) fn skipped(diagnostics: &[Diagnostic]) -> Vec<Span> {
    let mut spans: Vec<_> = diagnostics.iter().filter_map(|d| d.skipped).collect();
    spans.sort_unstable_by_key(|s| (s.file, s.start));
    spans
}

pub(crate) struct Tokens<'a> {
    source: &'a str,
    offset: usize,
    lexer: Lexer<'a>,
    skipped: &'a [Span],
}

impl<'a> Tokens<'a> {
    pub(crate) fn new(source: &'a str, span: Span, skipped: &'a [Span]) -> Self {
        let first = skipped.partition_point(|s| (s.file, s.start) < (span.file, span.start));
        let source = source.get(..span.end).unwrap_or_default();
        Self {
            source,
            offset: span.start,
            lexer: Lexer::new(source.get(span.start..).unwrap_or_default(), span.file),
            skipped: &skipped[first..],
        }
    }
}

impl<'a> Iterator for Tokens<'a> {
    type Item = Token<'a>;

    fn next(&mut self) -> Option<Self::Item> {
        loop {
            let mut token = self.lexer.next_token().ok()?;
            if token.kind == TokenKind::Eof {
                return None;
            }
            token.span.start += self.offset;
            token.span.end += self.offset;
            while let Some((s, rest)) = self.skipped.split_first()
                && s.file == token.span.file
                && s.end <= token.span.start
            {
                self.skipped = rest;
            }
            let Some((s, rest)) = self.skipped.split_first() else {
                return Some(token);
            };
            if s.file != token.span.file || s.start > token.span.start {
                return Some(token);
            }
            // Do not scan delimiters or strings inside an ErrorType. Only
            // the parser knows where the next reliable sibling starts.
            self.skipped = rest;
            self.offset = s.end;
            self.lexer = Lexer::new(self.source.get(s.end..)?, s.file);
        }
    }
}
