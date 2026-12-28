use super::*;
use lite::parser::lexer::{Token, TokenKind};

// A recovery slot is opaque to the signature walker. Empty text cannot
// occur in a real token here (Tree::tokens excludes EOF).
const ERROR_SLOT: &str = "";

// A nested signature owns its parameter commas, result suffix and throws.
// Advance by the AST shape so that a second throws belongs to the outer fn.
fn take(tokens: &mut &[Token<'_>], text: &str) {
    if tokens.first().is_some_and(|t| t.text == text) {
        *tokens = &tokens[1..];
    }
}

fn after_open<'a, 's>(tokens: &'a [Token<'s>]) -> &'a [Token<'s>] {
    tokens
        .iter()
        .position(|t| t.text == "(")
        .map_or(&[], |at| &tokens[at + 1..])
}

fn take_type<'a, 's>(rest: &mut &'a [Token<'s>], ty: &Ty) -> &'a [Token<'s>] {
    let tokens = *rest;
    if let Ty::Function(signature) = ty {
        *rest = after_open(tokens);
        for (mode, param) in &signature.params {
            take_mode(rest, *mode);
            take_type(rest, param);
            take(rest, ",");
        }
        take(rest, ")");
        take(rest, "->");
        take_type(rest, &signature.ret);
        if let Some(error) = &signature.throws {
            take(rest, "throws");
            take_type(rest, error);
        }
    } else if matches!(ty, Ty::Error) {
        take(rest, ERROR_SLOT);
    } else if let Some((_, tail)) = rest.split_first() {
        // Keep the path and its angle list together, leaving a following
        // throws clause or parameter separator to the enclosing signature.
        *rest = tail;
        while matches!(rest, [dot, _, ..] if dot.text == ".") {
            *rest = &rest[2..];
        }
        if rest.first().is_some_and(|t| t.text == "<") {
            let mut depth = 0;
            while let Some((token, tail)) = rest.split_first() {
                *rest = tail;
                match token.text {
                    "<" => depth += 1,
                    ">" => depth -= 1,
                    _ => {}
                }
                if depth == 0 {
                    break;
                }
            }
        }
        take(rest, "?");
    }
    &tokens[..tokens.len() - rest.len()]
}

fn take_mode(tokens: &mut &[Token<'_>], mode: Mode) {
    match mode {
        Mode::Mut => take(tokens, "mut"),
        Mode::Move => take(tokens, "move"),
        Mode::Read => {}
    }
}

fn extent(tokens: &[Token<'_>], gap: usize) -> Span {
    Span::new(
        tokens.first().map_or(gap, |t| t.span.start),
        tokens.last().map_or(gap, |t| t.span.end),
    )
}

impl Tree<'_> {
    pub(super) fn ty(&mut self, role: &str, ty: &TypeRef) -> Result<()> {
        if matches!(ty.ty, Ty::Error) {
            return self.error(role, "ErrorType", ty.span);
        }
        // Nested Ty::Error has no span. Preserve each discarded range as
        // one slot instead of rescanning its commas, arrows or throws. A
        // missing type occupies a zero-width slot after intervening trivia.
        let mut tokens = Vec::new();
        let mut cursor = ty.span.start;
        for d in self.diagnostics {
            let span = if let Some(skipped) = d.skipped {
                skipped
            } else if d.recovery == Some("error_node") && d.expected == ["type"] {
                Span::new(d.primary.start, d.primary.start)
            } else {
                continue;
            };
            if span.start < cursor || span.end > ty.span.end {
                continue;
            }
            tokens.extend(self.tokens(cursor, span.start));
            tokens.push(Token {
                kind: TokenKind::Symbol,
                text: ERROR_SLOT,
                span,
            });
            cursor = span.end;
        }
        tokens.extend(self.tokens(cursor, ty.span.end));
        self.type_node(role, &ty.ty, ty.span, &tokens)
    }

    // Only the outer TypeRef stores a span. Follow the seed's Ty children,
    // partitioning the bounded token slice to recover their individual ranges.
    fn type_node(&mut self, role: &str, ty: &Ty, span: Span, tokens: &[Token<'_>]) -> Result<()> {
        if matches!(ty, Ty::Error) {
            return self.error(role, "ErrorType", span);
        }
        if let Ty::Function(sig) = ty {
            return self.signature(role, sig, span, tokens);
        }
        if let Some((suffix, inner)) = tokens.split_last()
            && suffix.text == "?"
        {
            // Both T? and Option<T> can have Ty::Option. Shared<T>? instead
            // stores nullability on Ty::Shared itself.
            let base = match ty {
                Ty::Option(t) => t.as_ref(),
                _ => ty,
            };
            self.node(role, "OptionalType", span, 1, Plain)?;
            let end = inner.last().map_or(span.start, |t| t.span.end);
            return self.type_node("inner", base, Span::new(span.start, end), inner);
        }
        let shared;
        let args: &[Ty] = match ty {
            Ty::Generic(_, args) => args,
            Ty::Option(t) | Ty::List(t) | Ty::ListView(t) | Ty::ListBuilder(t) => {
                std::slice::from_ref(t)
            }
            Ty::Shared(name, _) => {
                shared = name.record();
                std::slice::from_ref(&shared)
            }
            _ => &[],
        };
        let path_end = tokens
            .iter()
            .position(|t| t.text == "<")
            .unwrap_or(tokens.len());
        let path: String = tokens[..path_end].iter().map(|t| t.text).collect();
        self.node(role, "Type", span, args.len(), Text(&path))?;
        let mut rest = tokens.get(path_end + 1..).unwrap_or_default();
        for arg in args {
            let part = take_type(&mut rest, arg);
            let gap = rest.first().map_or(span.end, |t| t.span.start);
            self.type_node("arg", arg, extent(part, gap), part)?;
            take(&mut rest, ",");
        }
        Ok(())
    }

    fn signature(
        &mut self,
        role: &str,
        sig: &FnType,
        span: Span,
        tokens: &[Token<'_>],
    ) -> Result<()> {
        self.node(
            role,
            "FunctionType",
            span,
            sig.params.len() + 1 + usize::from(sig.throws.is_some()),
            Environment(sig.mode),
        )?;
        let mut rest = after_open(tokens);
        let end = self.end_with_gap(span.end);
        for (mode, param) in &sig.params {
            let start = rest.first().map_or(end, |t| t.span.start);
            take_mode(&mut rest, *mode);
            let part = take_type(&mut rest, param);
            let inner = extent(part, rest.first().map_or(end, |t| t.span.start));
            self.node(
                "param",
                "FunctionArg",
                Span::new(start, inner.end),
                1,
                Passing(*mode),
            )?;
            self.type_node("type", param, inner, part)?;
            take(&mut rest, ",");
        }
        take(&mut rest, ")");
        take(&mut rest, "->");
        let ret = take_type(&mut rest, &sig.ret);
        let gap = rest.first().map_or(end, |t| t.span.start);
        self.type_node("return", &sig.ret, extent(ret, gap), ret)?;
        if let Some(error) = &sig.throws {
            take(&mut rest, "throws");
            self.type_node("throws", error, extent(rest, end), rest)?;
        }
        Ok(())
    }

    pub(super) fn type_args(&mut self, args: &[TypeRef]) -> Result<()> {
        for arg in args {
            self.ty("arg", arg)?;
        }
        Ok(())
    }
}
