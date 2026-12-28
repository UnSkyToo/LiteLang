//! Recover boundaries that the raw AST doesn't store. Never tokenize across
//! statement/expression bodies (notably interpolation holes and strings).
use super::*;
use crate::parser::lexer::{Lexer, Token, TokenKind};

pub(super) fn tokens(source: &str, span: Span) -> impl Iterator<Item = Token<'_>> {
    let mut lexer = Lexer::new(
        source.get(span.start..span.end).unwrap_or_default(),
        span.file,
    );
    std::iter::from_fn(move || {
        let mut t = lexer.next_token().ok()?;
        if t.kind == TokenKind::Eof {
            return None;
        }
        t.span.start += span.start;
        t.span.end += span.start;
        Some(t)
    })
}

pub(super) fn closed(source: &str, before: Span, limit: usize, delimiter: &str) -> usize {
    tokens(source, Span::at(before.file, before.end, limit))
        .next()
        .filter(|t| t.text == delimiter)
        .map_or(before.end, |t| t.span.end)
}

impl Binder<'_, '_> {
    pub(super) fn block_span(&self, outer: Span, start: usize, stmts: &Block) -> Span {
        let limit = stmts.first().map_or(outer.end, |s| s.span.start);
        let head = Span::at(outer.file, start, limit);
        let open = tokens(self.source, head)
            .find(|t| t.text == "{")
            .map_or(Span::at(outer.file, start, start), |t| t.span);
        let before = stmts.last().map_or(open, |s| s.span);
        let end = closed(self.source, before, outer.end, "}");
        Span::at(outer.file, open.start, end)
    }

    // A generic pattern stores the variant *after* the type arguments in
    // the same Name. Its arguments have separate TypeRefs.
    pub(super) fn path_parts(&self, path: &Name) -> Vec<Name> {
        let mut depth = 0usize;
        let mut names = vec![];
        for t in tokens(self.source, path.span) {
            match t.text {
                "<" => depth += 1,
                ">" => depth = depth.saturating_sub(1),
                _ if depth == 0 && t.kind == TokenKind::Word => {
                    names.push(Name {
                        text: t.text.into(),
                        span: t.span,
                    });
                }
                _ => {}
            }
        }
        names
    }

    pub(super) fn ty(&mut self, ty: &TypeRef) {
        if ty.ty == Ty::Error {
            return;
        }
        // Nested Ty values have lost their own spans and even their spelling
        // (Option<T> vs T?). Partition the bounded token range by type slots.
        let tokens: Vec<_> = tokens(self.source, ty.span).collect();
        self.type_slot(&ty.ty, &tokens);
    }

    fn type_slot(&mut self, ty: &Ty, tokens: &[Token<'_>]) {
        if ty == &Ty::Error {
            return;
        }
        let mut ty = ty;
        if tokens.last().is_some_and(|t| t.text == "?")
            && let Ty::Option(inner) = ty
        {
            ty = inner;
        }
        let head = tokens
            .iter()
            .position(|t| t.text == "<")
            .unwrap_or(tokens.len());
        let names = tokens[..head]
            .iter()
            .filter(|t| t.kind == TokenKind::Word)
            .map(|t| Name {
                text: t.text.into(),
                span: t.span,
            })
            .collect::<Vec<_>>();
        self.path(&names, "type");
        if head == tokens.len() {
            return;
        }
        let shared;
        let args: &[Ty] = match ty {
            Ty::Generic(_, children) => children,
            Ty::Option(t) | Ty::List(t) | Ty::ListBuilder(t) | Ty::ListView(t) => {
                std::slice::from_ref(t)
            }
            Ty::Shared(target, _) => {
                shared = target.record();
                std::slice::from_ref(&shared)
            }
            _ => return,
        };
        let mut rest = &tokens[head + 1..];
        for arg in args {
            let mut depth = 0;
            let boundary = rest
                .iter()
                .position(|t| {
                    match t.text {
                        "," | ">" if depth == 0 => return true,
                        "<" => depth += 1,
                        ">" => depth -= 1,
                        _ => {}
                    }
                    false
                })
                .unwrap_or(rest.len());
            self.type_slot(arg, &rest[..boundary]);
            rest = rest.get(boundary + 1..).unwrap_or_default();
        }
    }
}
