//! Scan only gaps between known syntax nodes. A source search for punctuation
//! would also match braces and delimiters in comments, strings and nested blocks.
use super::*;
use lite::parser::lexer::{Lexer, Token, TokenKind};

impl<'a> Tree<'a> {
    pub(super) fn tokens(
        &self,
        start: usize,
        end: usize,
    ) -> impl Iterator<Item = Token<'a>> + use<'a> {
        let mut lexer = Lexer::new(self.source.get(start..end).unwrap_or_default(), 0);
        std::iter::from_fn(move || {
            let mut token = lexer.next_token().ok()?;
            if token.kind == TokenKind::Eof {
                return None;
            }
            token.span.start += start;
            token.span.end += start;
            Some(token)
        })
    }

    // Inserted delimiters end at the previous real token, before trivia.
    pub(super) fn closed(&self, after: usize, end: usize, delimiter: &str) -> usize {
        self.tokens(after, end)
            .next()
            .filter(|t| t.text == delimiter)
            .map_or(after, |t| t.span.end)
    }

    pub(super) fn block_span(&self, after: usize, end: usize, body: &Block) -> Span {
        let header_end = body.first().map_or(end, |s| s.span.start);
        let open = self
            .tokens(after, header_end)
            .find(|t| t.text == "{")
            .map_or(Span::new(after, after), |t| t.span);
        let last = body.last().map_or(open.end, |s| s.span.end);
        Span::new(open.start, self.closed(last, end, "}"))
    }
}
