use super::*;
use probe::generic_suffix;

impl Parser<'_> {
    pub(super) fn expression(&mut self, depth: usize) -> Result<Expr> {
        let mut height = 0;
        let expr = self.pratt(depth, 0, &mut height)?;
        self.deepest = self.deepest.max(depth + height - 1);
        Ok(expr)
    }

    // Both recursion and the resulting tree must be bounded. A long left-associative
    // chain needs little parser stack but could overflow the stack when dropped.
    pub(super) fn pratt(
        &mut self,
        depth: usize,
        min: u8,
        parent_height: &mut usize,
    ) -> Result<Expr> {
        self.check_lookahead()?;
        Self::check_depth(depth, self.current.span)?;
        if !self.starts_value() {
            *parent_height = (*parent_height).max(1);
            return Ok(Expr {
                kind: ExprKind::Error,
                span: self.gap("expression")?,
            });
        }
        let path = is_identifier(self.current);
        let start = self.current.span.start;
        let mut height = 0;
        let kind = self.prefix(depth, &mut height)?;
        // A collection starts with an identifier but is not a generic call target.
        let path = path && matches!(kind, ExprKind::Name(_));
        let left = Expr {
            kind,
            span: self.since(start),
        };
        let result = self.tail(depth, min, &mut height, left, path)?;
        *parent_height = (*parent_height).max(height + 1);
        Ok(result)
    }

    // Keep the postfix parser's temporaries out of recursive prefix frames.
    fn tail(
        &mut self,
        depth: usize,
        min: u8,
        height: &mut usize,
        mut left: Expr,
        mut path: bool,
    ) -> Result<Expr> {
        let start = left.span.start;
        let mut propagated = false;
        loop {
            let token = self.current;
            if path && token.text == "<" && self.generic_application() {
                let args = self.type_args(depth)?;
                left = Expr {
                    kind: ExprKind::Generic(Box::new(left), args),
                    span: self.since(start),
                };
                path = false;
                continue;
            }
            if propagated && matches!(token.text, "." | "?.") {
                self.unparenthesized()?;
            }
            // A method may have type arguments even when its receiver is
            // a call, a subscript, or a constructed generic value.
            path = token.text == ".";
            propagated = false;
            let mut next_height = *height + 1;
            let kind = match token.text {
                "[" => self.subscript(left, depth, &mut next_height)?,
                "." | "?." => {
                    self.advance()?;
                    let name = self.name()?;
                    if token.text == "?." {
                        ExprKind::OptionalMember(Box::new(left), name)
                    } else {
                        ExprKind::Member(Box::new(left), name)
                    }
                }
                "(" => ExprKind::Call(Box::new(left), self.arguments(depth, &mut next_height)?),
                "?" if matches!(left.kind, ExprKind::Call(..)) => {
                    self.advance()?;
                    propagated = true;
                    ExprKind::Try(Box::new(left), self.mapping()?)
                }
                "with" => {
                    self.advance()?;
                    let fields = self.updates(|p| {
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
                    let right_min = if op == BinOp::Coalesce {
                        precedence
                    } else {
                        precedence + 1
                    };
                    let right = self.pratt(depth + 1, right_min, &mut next_height)?;
                    ExprKind::Binary(op, Box::new(left), Box::new(right))
                }
            };
            *height = next_height;
            Self::check_depth(depth + *height, token.span)?;
            left = Expr {
                kind,
                span: self.since(start),
            };
        }
        Ok(left)
    }

    fn generic_application(&self) -> bool {
        match generic_suffix(self.lexer.clone()) {
            Some("(" | "." | ";" | "," | "}" | ":" | "") => true,
            Some(")" | "]") => self.delimiters > 0,
            _ => false,
        }
    }

    fn unparenthesized(&mut self) -> Result<()> {
        let mut d = Diagnostic::new(
            "E1102",
            self.current.span,
            "传播后访问成员需要给传播表达式加括号",
        )
        .suggest("parenthesize", "先传播调用错误，再读取成功结果的成员");
        d.found = Some(self.current.text.into());
        d.recovery = Some("error_node");
        self.report(Box::new(d))
    }

    fn mapping(&mut self) -> Result<Option<Name>> {
        let invalid = |span| -> Box<Diagnostic> {
            Diagnostic::new("E0803", span, "错误映射应写成 ?(错误类型.分支)").into()
        };
        if !self.eat("(")? {
            if is_identifier(self.current) {
                return Err(invalid(self.current.span));
            }
            return Ok(None);
        }
        if !is_identifier(self.current) {
            return Err(invalid(self.current.span));
        }
        let path = self.path()?;
        if !self.eat(")")? {
            return Err(invalid(self.current.span));
        }
        Ok(Some(path))
    }

    fn prefix(&mut self, depth: usize, height: &mut usize) -> Result<ExprKind> {
        let token = self.current;
        if (is_identifier(token) || matches!(token.text, "(" | "["))
            && probe::lambda(token, &self.lexer)
        {
            return self.lambda(depth, height);
        }
        match token.text {
            "[" => self.items(depth, height, false, "]").map(ExprKind::List),
            "Dictionary" | "DictionaryBuilder" | "Set" | "SetBuilder"
                if self.starts_initializer() =>
            {
                let name = self.name()?;
                let types = self.type_args(depth)?;
                let dictionary = matches!(token.text, "Dictionary" | "DictionaryBuilder");
                let items = self.items(depth, height, dictionary, "}")?;
                Ok(ExprKind::Collection(name, types, items))
            }
            "match" => self.match_expression(depth, height),
            "{" => {
                // Include the deepest statement/expression when bounding postfix chains.
                let outer = std::mem::replace(&mut self.deepest, depth);
                let body = self.block(depth)?;
                *height = self.deepest - depth;
                self.deepest = outer;
                Ok(ExprKind::Block(body))
            }
            "\"" | "$\"" => self.string(depth, height),
            "(" => self.group(depth, height),
            "-" | "!" => self.unary(depth, height),
            "shared" => self.shared(depth, height),
            _ => self.atom(),
        }
    }

    fn lambda_binding(&mut self) -> Result<LambdaBinding> {
        let start = self.current.span.start;
        let mode = self.mode()?;
        let name = self.name()?;
        Ok(LambdaBinding {
            mode,
            name,
            span: self.since(start),
        })
    }

    fn lambda_bindings(&mut self, close: &str) -> Result<Vec<LambdaBinding>> {
        let mut bindings = Vec::new();
        if !self.eat(close)? {
            loop {
                bindings.push(self.lambda_binding()?);
                if !self.eat(",")? {
                    break;
                }
            }
            self.expect(close)?;
        }
        Ok(bindings)
    }

    fn lambda(&mut self, depth: usize, height: &mut usize) -> Result<ExprKind> {
        let captures = if self.eat("[")? {
            self.lambda_bindings("]")?
        } else {
            Vec::new()
        };
        let params = if self.eat("(")? {
            self.lambda_bindings(")")?
        } else {
            vec![self.lambda_binding()?]
        };
        self.expect("=>")?;
        let body = if self.current.text == "{" {
            let start = self.current.span.start;
            let outer = std::mem::replace(&mut self.deepest, depth);
            let block = self.block(depth)?;
            *height = self.deepest - depth;
            self.deepest = outer;
            LambdaBody::Block(block, self.since(start))
        } else {
            LambdaBody::Expr(self.pratt(depth + 1, 0, height)?)
        };
        Ok(ExprKind::Lambda(Box::new(Lambda {
            captures,
            params,
            body,
        })))
    }

    fn group(&mut self, depth: usize, height: &mut usize) -> Result<ExprKind> {
        self.advance()?;
        self.delimiters += 1;
        let inner = self.pratt(depth + 1, 0, height)?;
        self.delimiters -= 1;
        self.need(")", false)?;
        Ok(inner.kind)
    }

    fn unary(&mut self, depth: usize, height: &mut usize) -> Result<ExprKind> {
        let op = if self.advance()?.text == "-" {
            UnOp::Neg
        } else {
            UnOp::Not
        };
        let operand = self.pratt(depth + 1, 7, height)?;
        Ok(ExprKind::Unary(op, Box::new(operand)))
    }

    fn shared(&mut self, depth: usize, height: &mut usize) -> Result<ExprKind> {
        self.advance()?;
        let name = self.path()?;
        let types = self.type_args(depth + 1)?;
        let args = self.arguments(depth, height)?;
        if types.is_empty() {
            Ok(ExprKind::Shared(name, args))
        } else {
            Ok(ExprKind::SharedGeneric(name, types, args))
        }
    }

    fn match_expression(&mut self, depth: usize, height: &mut usize) -> Result<ExprKind> {
        let subject = self.match_subject(depth, height)?;
        let arms = self.arms(depth, true, |p| {
            if p.eat("=>")? {
                return p.pratt(depth + 1, 0, height);
            }
            // The pattern was complete. Keep it and give the damaged
            // result its own error node, including a half-written arrow.
            let start = p.current.span.start;
            let span = if matches!(p.current.text, "" | "," | "}" | ")" | "]" | ";") {
                p.gap("=>")?
            } else {
                p.synchronize(p.expected("=>"), start, Boundary::Arm, depth)?
            };
            *height = (*height).max(1);
            Ok(Expr {
                kind: ExprKind::Error,
                span,
            })
        })?;
        Ok(ExprKind::Match(Box::new(subject), arms))
    }

    fn atom(&mut self) -> Result<ExprKind> {
        let token = self.current;
        let kind = match token.kind {
            TokenKind::Byte(value) => ExprKind::Byte(value),
            TokenKind::Char(value) => ExprKind::Char(value),
            TokenKind::Word if matches!(token.text, "true" | "false") => {
                ExprKind::Bool(token.text == "true")
            }
            TokenKind::Word if token.text == "null" => ExprKind::Null,
            _ if is_identifier(token) => ExprKind::Name(token.name()),
            TokenKind::Digits => {
                let n = token
                    .text
                    .parse()
                    .map_err(|_| Diagnostic::new("E0007", token.span, "整数常量超出 int 范围"))?;
                ExprKind::Int(n)
            }
            _ => return Err(self.expected("expression")),
        };
        self.advance()?;
        Ok(kind)
    }

    pub(super) fn starts_value(&self) -> bool {
        is_identifier(self.current)
            || matches!(
                self.current.kind,
                TokenKind::Digits
                    | TokenKind::Byte(_)
                    | TokenKind::Char(_)
                    | TokenKind::StringStart
                    | TokenKind::InterpolatedStart
            )
            || matches!(
                self.current.text,
                "[" | "{" | "(" | "-" | "!" | "match" | "shared" | "true" | "false" | "null"
            )
    }

    // Only an unqualified collection name can introduce an initializer.
    // Set<T>() and Set<T>.From(...) still take the ordinary postfix path.
    fn starts_initializer(&self) -> bool {
        let mut probe = self.lexer.clone();
        match probe.next_token() {
            Ok(t) if t.text == "{" => true,
            Ok(t) if t.text == "<" => generic_suffix(probe) == Some("{"),
            _ => false,
        }
    }

    fn items(
        &mut self,
        depth: usize,
        height: &mut usize,
        dictionary: bool,
        close: &str,
    ) -> Result<Vec<Expr>> {
        self.advance()?;
        self.delimiters += 1;
        let mut items = vec![];
        while !matches!(self.current.text, "]" | "}" | ")" | ";" | "") {
            let before = self.current.span.start;
            let item = if self.current.text == ".." || dictionary {
                // Count the Spread or Pair itself in the depth of the resulting tree.
                let mut inner = 0;
                let kind = if self.eat("..")? {
                    ExprKind::Spread(Box::new(self.pratt(depth + 2, 0, &mut inner)?))
                } else {
                    let key = self.pratt(depth + 2, 0, &mut inner)?;
                    self.need(":", false)?;
                    let value = self.pratt(depth + 2, 0, &mut inner)?;
                    ExprKind::Pair(Box::new(key), Box::new(value))
                };
                *height = (*height).max(inner + 1);
                Expr {
                    kind,
                    span: self.since(before),
                }
            } else {
                self.pratt(depth + 1, 0, height)?
            };
            // A pair in a set (or a second colon in a dictionary item) must
            // not let the initializer's closing brace end the enclosing block.
            if self.current.text == ":" {
                let span =
                    self.synchronize(self.expected(","), before, Boundary::Argument, depth)?;
                items.push(Expr {
                    kind: ExprKind::Error,
                    span,
                });
            } else {
                items.push(item);
            }
            if self.eat(",")? {
                continue;
            }
            if self.current.span.start == before
                || !(self.starts_value() || self.current.text == "..")
            {
                break;
            }
            self.need(",", false)?;
        }
        self.delimiters -= 1;
        self.need(close, false)?;
        Ok(items)
    }

    fn endpoint(&mut self, depth: usize, height: &mut usize) -> Result<Box<Expr>> {
        let start = self.current.span.start;
        if !self.eat("^")? {
            return self.pratt(depth + 1, 0, height).map(Box::new);
        }
        let mut inner = 0;
        let expr = self.pratt(depth + 2, 0, &mut inner)?;
        *height = (*height).max(inner + 1);
        Ok(Box::new(Expr {
            kind: ExprKind::FromEnd(Box::new(expr)),
            span: self.since(start),
        }))
    }

    fn subscript(&mut self, left: Expr, depth: usize, height: &mut usize) -> Result<ExprKind> {
        self.advance()?;
        self.delimiters += 1;
        let first = if self.current.text == ".." {
            None
        } else {
            Some(self.endpoint(depth, height)?)
        };
        let kind = if self.eat("..")? {
            let end = if self.current.text == "]" {
                None
            } else {
                Some(self.endpoint(depth, height)?)
            };
            ExprKind::Slice(Box::new(left), first, end)
        } else {
            ExprKind::Index(
                Box::new(left),
                first.expect("only '..' omits the first endpoint"),
            )
        };
        self.delimiters -= 1;
        self.need("]", false)?;
        Ok(kind)
    }

    fn updates(
        &mut self,
        mut item: impl FnMut(&mut Self) -> Result<(Name, Expr)>,
    ) -> Result<Vec<(Name, Expr)>> {
        self.expect("{")?;
        let mut fields = vec![];
        if !self.eat("}")? {
            loop {
                fields.push(item(self)?);
                if self.eat(",")? {
                    continue;
                }
                if !is_identifier(self.current) {
                    break;
                }
                self.need(",", false)?;
            }
            self.need("}", false)?;
        }
        Ok(fields)
    }

    fn arguments(&mut self, depth: usize, height: &mut usize) -> Result<Vec<Arg>> {
        self.expect("(")?;
        let before = self.diagnostics.len();
        self.calls += 1;
        let call = self.calls;
        self.delimiters += 1;
        let mut args = vec![];
        if self.current.text != ")" {
            loop {
                let start = self.current.span.start;
                let mode = self.mode()?;
                let expr = self.pratt(depth + 1, 0, height)?;
                let span = Span::at(expr.span.file, start, expr.span.end);
                args.push(Arg { mode, expr, span });
                if self.eat(",")? {
                    continue;
                }
                if matches!(self.current.text, ")" | "]" | "}" | "" | ";")
                    || self.starts_statement()
                {
                    break;
                }
                if self.starts_value() || matches!(self.current.text, "move" | "mut") {
                    self.need(",", false)?;
                } else {
                    let at = self.current.span.start;
                    let span =
                        self.synchronize(self.expected("argument"), at, Boundary::Argument, depth)?;
                    args.push(Arg {
                        mode: Mode::Read,
                        expr: Expr {
                            kind: ExprKind::Error,
                            span,
                        },
                        span,
                    });
                    if !self.eat(",")? {
                        break;
                    }
                }
            }
        }
        self.delimiters -= 1;
        // In F(G(a,b); even the ownership of the comma can be ambiguous.
        let automatic = self.current.text == ";"
            && self.delimiters == 0
            && self.calls == call
            && self.diagnostics.len() == before;
        self.need(")", automatic)?;
        Ok(args)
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
            let outer = self.hole.replace(delimiter.span);
            let start = self.current.span.start;
            let delimiters = self.delimiters;
            let checkpoint = self.diagnostics.len();
            self.delimiters += 1;
            let expr = match self.pratt(depth + 1, 0, height) {
                Ok(expr) => expr,
                Err(error) => {
                    let span = self.discard(error, start, Boundary::Hole, depth + 1, checkpoint)?;
                    Expr {
                        kind: ExprKind::Error,
                        span,
                    }
                }
            };
            self.check_lookahead()?;
            self.delimiters = delimiters;
            self.hole = outer;
            parts.push(expr);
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
}

fn binary(text: &str) -> Option<(BinOp, u8)> {
    use BinOp::*;
    Some(match text {
        "??" => (Coalesce, 0),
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
