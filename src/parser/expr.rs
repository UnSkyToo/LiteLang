use super::*;

impl Parser<'_> {
    pub(super) fn expression(&mut self, depth: usize) -> Result<Expr> {
        self.pratt(depth, 0, &mut 0)
    }

    // Both recursion and the resulting tree must be bounded. A long left-associative
    // chain needs little parser stack but could overflow the stack when dropped.
    fn pratt(&mut self, depth: usize, min: u8, parent_height: &mut usize) -> Result<Expr> {
        Self::check_depth(depth, self.current.span)?;
        let start = self.current.span.start;
        let mut height = 0;
        let kind = self.prefix(depth, &mut height)?;
        let mut left = Expr {
            kind,
            span: self.since(start),
        };
        loop {
            let token = self.current;
            let mut next_height = height + 1;
            let kind = match token.text {
                "[" => return Err(self.index_error()),
                "." => {
                    self.advance()?;
                    ExprKind::Member(Box::new(left), self.name()?)
                }
                "(" => ExprKind::Call(Box::new(left), self.arguments(depth, &mut next_height)?),
                "with" => {
                    self.advance()?;
                    let fields = self.list("{", "}", |p| {
                        let name = p.name()?;
                        p.expect("=")?;
                        Ok((name, p.pratt(depth + 1, 0, &mut next_height)?))
                    })?;
                    ExprKind::With(Box::new(left), fields)
                }
                _ => {
                    let Some((op, precedence)) = binary(token.text) else {
                        break;
                    };
                    if precedence < min {
                        break;
                    }
                    self.advance()?;
                    let right = self.pratt(depth + 1, precedence + 1, &mut next_height)?;
                    ExprKind::Binary(op, Box::new(left), Box::new(right))
                }
            };
            height = next_height;
            Self::check_depth(depth + height, token.span)?;
            left = Expr {
                kind,
                span: self.since(start),
            };
        }
        *parent_height = (*parent_height).max(height + 1);
        Ok(left)
    }

    fn prefix(&mut self, depth: usize, height: &mut usize) -> Result<ExprKind> {
        let token = self.current;
        match token.text {
            "\"" | "$\"" => return self.string(depth, height),
            "(" => {
                self.advance()?;
                let inner = self.pratt(depth + 1, 0, height)?;
                self.expect(")")?;
                return Ok(inner.kind);
            }
            "-" | "!" => {
                self.advance()?;
                let op = if token.text == "-" {
                    UnOp::Neg
                } else {
                    UnOp::Not
                };
                let operand = self.pratt(depth + 1, 7, height)?;
                return Ok(ExprKind::Unary(op, Box::new(operand)));
            }
            "shared" => {
                self.advance()?;
                let name = self.name()?;
                return Ok(ExprKind::Shared(name, self.arguments(depth, height)?));
            }
            _ => {}
        }
        let kind = match token.text {
            "true" | "false" => ExprKind::Bool(token.text == "true"),
            "null" => ExprKind::Null,
            text if is_identifier(text) => ExprKind::Name(token.name()),
            text if text.starts_with(|c: char| c.is_ascii_digit()) => {
                let n = text
                    .parse()
                    .map_err(|_| Diagnostic::new("E0007", token.span, "整数常量超出 int 范围"))?;
                ExprKind::Int(n)
            }
            _ => return Err(self.expected("表达式")),
        };
        self.advance()?;
        Ok(kind)
    }

    fn arguments(&mut self, depth: usize, height: &mut usize) -> Result<Vec<Arg>> {
        self.list("(", ")", |p| {
            let start = p.current.span.start;
            let mode = p.mode()?;
            let expr = p.pratt(depth + 1, 0, height)?;
            Ok(Arg {
                mode,
                expr,
                span: p.since(start),
            })
        })
    }

    fn string(&mut self, depth: usize, height: &mut usize) -> Result<ExprKind> {
        let opening = self.current;
        let mut parts = Vec::new();
        loop {
            let (text, span, delimiter) = self.lexer.string_part(opening)?;
            self.current = delimiter;
            self.advance()?;
            if opening.text == "\"" {
                return Ok(ExprKind::String(text));
            }
            if !text.is_empty() {
                parts.push(Expr {
                    kind: ExprKind::String(text),
                    span,
                });
            }
            if delimiter.text == "\"" {
                return Ok(ExprKind::Interpolate(parts));
            }
            parts.push(self.pratt(depth + 1, 0, height)?);
            // The lexer is already just past '}'. Resume in string mode, so
            // whitespace, quotes and // following the hole remain literal text.
            if self.current.text != "}" {
                return Err(Diagnostic::new(
                    "E0003",
                    self.current.span,
                    "插值表达式缺少结束花括号 '}'",
                )
                .related(delimiter.span, "interpolation_start")
                .into());
            }
        }
    }

    fn index_error(&self) -> Box<Diagnostic> {
        Diagnostic::new(
            "E0008",
            self.current.span,
            "不支持下标访问 s[i]。字符串的 UTF-8 字节与 Unicode 标量并不一一对应",
        )
        .suggest("byte_length", "s.ByteLength 返回 UTF-8 字节数")
        .suggest(
            "rune_count",
            "s.RuneCount() 扫描字符串并返回 Unicode 标量数",
        )
        .into()
    }
}

fn binary(text: &str) -> Option<(BinOp, u8)> {
    use BinOp::*;
    Some(match text {
        "||" => (Or, 1),
        "&&" => (And, 2),
        "==" => (Eq, 3),
        "!=" => (Ne, 3),
        "<" => (Lt, 4),
        "<=" => (Le, 4),
        ">" => (Gt, 4),
        ">=" => (Ge, 4),
        "+" => (Add, 5),
        "-" => (Sub, 5),
        "*" => (Mul, 6),
        "/" => (Div, 6),
        "%" => (Rem, 6),
        _ => return None,
    })
}
