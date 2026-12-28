use super::*;
use lite::parser::lexer::Token;

impl Tree<'_> {
    pub(super) fn ty(&mut self, role: &str, ty: &TypeRef) -> Result<()> {
        let tokens: Vec<_> = self.tokens(ty.span.start, ty.span.end).collect();
        self.type_node(role, &ty.ty, ty.span, &tokens)
    }

    // Only the outer TypeRef stores a span. Follow the seed's Ty children,
    // partitioning the bounded token slice to recover their individual ranges.
    fn type_node(&mut self, role: &str, ty: &Ty, span: Span, tokens: &[Token<'_>]) -> Result<()> {
        if matches!(ty, Ty::Error) {
            return self.error(role, "ErrorType", span);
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
            let mut depth = 0;
            let boundary = rest
                .iter()
                .position(|token| {
                    match token.text {
                        ">" | "," if depth == 0 => return true,
                        "<" => depth += 1,
                        ">" => depth -= 1,
                        _ => {}
                    }
                    false
                })
                .unwrap_or(rest.len());
            let start = rest.first().map_or(span.end, |t| t.span.start);
            let end = rest[..boundary].last().map_or(start, |t| t.span.end);
            self.type_node("arg", arg, Span::new(start, end), &rest[..boundary])?;
            rest = rest.get(boundary + 1..).unwrap_or_default();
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
