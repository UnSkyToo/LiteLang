//! Recovery boundaries own their closing tokens. Never search source text for
//! punctuation: comments, quoted strings and nested calls may contain it too.
use super::*;

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Boundary {
    Declaration,
    Member,
    Statement,
    Parameter,
    Type,
    Argument,
    Arm,
    Hole,
}

impl Parser<'_> {
    pub(super) fn expected(&self, what: &str) -> Box<Diagnostic> {
        let found = if self.current.kind == TokenKind::Eof {
            "EOF"
        } else {
            self.current.text
        };
        let description = match what {
            "identifier" => "标识符",
            "expression" => "表达式",
            "statement" => "语句",
            "declaration" => "顶层声明",
            "member" => "成员声明",
            "type" => "类型名",
            "parameter" => "参数",
            "arm" => "匹配分支",
            _ => what,
        };
        let mut d = Diagnostic::new(
            "E0005",
            self.current.span,
            format!("此处需要 {description}，实际为 {found}"),
        );
        d.expected.push(what.into());
        d.found = Some(found.into());
        Box::new(d)
    }

    pub(super) fn check_lookahead(&mut self) -> Result<()> {
        if let Some(failure) = self.pending.take() {
            return Err(failure);
        }
        if self.current.kind == TokenKind::Eof
            && let Some(opening) = self.hole
        {
            return Err(Diagnostic::new("E0003", opening, "插值表达式缺少结束花括号 '}'").into());
        }
        Ok(())
    }

    pub(super) fn report(&mut self, d: Box<Diagnostic>) -> Result<()> {
        // A single boundary can close several nested, unfinished calls.
        // Repeating the same proposed token at the same location is ambiguous.
        if let Some(last) = self.diagnostics.last_mut()
            && d.inserted.is_some()
            && last.inserted == d.inserted
            && last.primary == d.primary
        {
            last.fixes.clear();
            return Ok(());
        }
        if self.diagnostics.len() == MAX_ERRORS {
            return Err(d);
        }
        self.diagnostics.push(*d);
        Ok(())
    }

    pub(super) fn need(&mut self, text: &str, automatic: bool) -> Result<()> {
        if self.eat(text)? {
            return Ok(());
        }
        self.check_lookahead()?;
        let at = Span::at(self.current.span.file, self.previous_end, self.previous_end);
        let mut d = self.expected(text);
        d.recovery = Some("insert_missing_token");
        d.inserted = Some((at, text.into()));
        d.related.push((at, "insertion".into()));
        if automatic {
            debug_assert!(matches!(text, ";" | ")"));
            d.fixes.push(Fix {
                title: format!("插入 '{text}'"),
                applicability: "automatic",
                effects: vec!["insert_delimiter".into()],
                edits: vec![(at, text.into())],
            });
        }
        self.report(d)
    }

    pub(super) fn gap(&mut self, what: &str) -> Result<Span> {
        self.check_lookahead()?;
        let mut d = self.expected(what);
        d.recovery = Some("error_node");
        self.report(d)?;
        let at = self.current.span;
        // At EOF the declaration must still end at its last real token.
        // The project loader uses this point to discard an incomplete UTF-8 prefix.
        if self.current.kind != TokenKind::Eof {
            self.gap_end = at.start;
        }
        let mut span = Span::at(at.file, at.start, at.start);
        self.context += 1;
        span.context = self.context;
        Ok(span)
    }

    pub(super) fn starts_statement(&self) -> bool {
        matches!(
            self.current.text,
            "let"
                | "var"
                | "return"
                | "break"
                | "continue"
                | "throw"
                | "yield"
                | "while"
                | "foreach"
                | "match"
                | "if"
        )
    }

    pub(super) fn starts_declaration(&self) -> bool {
        self.declaration_keyword()
            || is_identifier(self.current)
                && self.lexer.clone().next_token().is_ok_and(is_identifier)
    }

    pub(super) fn declaration_keyword(&self) -> bool {
        matches!(
            self.current.text,
            "pub" | "type" | "mutable" | "unique" | "enum" | "interface" | "import"
        ) || self.key_modifier()
    }

    pub(super) fn key_modifier(&self) -> bool {
        self.current.text == "key"
            && self
                .lexer
                .clone()
                .next_token()
                .is_ok_and(|t| matches!(t.text, "type" | "enum"))
    }

    // An outer error node replaces its provisional children. Keep their
    // first cause without touching diagnostics of earlier siblings.
    fn take_cause(&mut self, checkpoint: usize) -> Option<Box<Diagnostic>> {
        let index = self.diagnostics[checkpoint..].iter().position(|d| {
            d.code == "E0005" && matches!(d.recovery, Some("error_node" | "synchronize"))
        })?;
        let root = checkpoint + index;
        let error = self.diagnostics.remove(root);
        self.diagnostics.truncate(root);
        Some(Box::new(error))
    }

    // Match arms and interface methods require real patterns and names.
    // If recovery rejected every item, move its first cause to the enclosing
    // error node instead of claiming the list was intentionally empty.
    pub(super) fn reject_empty(&mut self, checkpoint: usize) -> Result<()> {
        if let Some(mut error) = self.take_cause(checkpoint) {
            error.skipped = Some(self.since(error.primary.start));
            return Err(error);
        }
        Ok(())
    }

    pub(super) fn synchronize(
        &mut self,
        d: Box<Diagnostic>,
        start: usize,
        boundary: Boundary,
        depth: usize,
    ) -> Result<Span> {
        // A rejected arm may already have diagnosed type arguments in
        // its pattern. Their nodes disappear along with the pattern.
        let mut checkpoint = self.diagnostics.len();
        if boundary == Boundary::Arm {
            while checkpoint > 0 && self.diagnostics[checkpoint - 1].primary.start >= start {
                checkpoint -= 1;
            }
        }
        self.discard(d, start, boundary, depth, checkpoint)
    }

    pub(super) fn discard(
        &mut self,
        mut d: Box<Diagnostic>,
        start: usize,
        boundary: Boundary,
        depth: usize,
        checkpoint: usize,
    ) -> Result<Span> {
        if self.diagnostics.len() == MAX_ERRORS
            || !matches!(
                d.code,
                "E0005" | "E0704" | "E0802" | "E0803" | "E0007" | "E1102"
            )
        {
            return Err(d);
        }
        self.check_lookahead()?;
        let failed_at = self.current.span.start;
        if d.found.is_none() && d.primary == self.current.span {
            d.found = self.expected("").found;
        }
        if d.skipped.is_none() {
            self.skip(
                boundary,
                depth,
                if boundary == Boundary::Statement {
                    failed_at
                } else {
                    start
                },
            )?;
        } else if boundary == Boundary::Statement {
            // An already discarded match can still own its statement terminator.
            self.eat(";")?;
        }
        let mut span = self.since(start);
        // The offending delimiter may follow trivia and belong to the caller.
        // The skipped range then runs up to, but excludes, that delimiter.
        span.end = span.end.max(d.primary.start);
        if d.code == "E0005"
            && let Some(cause) = self.take_cause(checkpoint)
        {
            d = cause;
        }
        d.recovery = Some("synchronize");
        d.skipped = Some(span);
        self.report(d)?;
        Ok(span)
    }

    fn skip(&mut self, boundary: Boundary, depth: usize, start: usize) -> Result<()> {
        use Boundary::*;
        let mut level = 0;
        let item = matches!(boundary, Parameter | Type | Argument | Arm);
        while self.current.kind != TokenKind::Eof {
            let token = self.current;
            if level == 0 && boundary != Hole {
                if item && matches!(token.text, "," | ")" | "]" | "}" | ";")
                    || boundary == Type && matches!(token.text, ">" | "=" | "{")
                    || token.text == "}" && boundary != Declaration
                    || token.span.start > start
                        && match boundary {
                            Statement => self.starts_statement(),
                            Declaration => self.starts_declaration(),
                            _ => false,
                        }
                {
                    return Ok(());
                }
                if self.eat(";")? {
                    return Ok(());
                }
            }
            if matches!(
                token.kind,
                TokenKind::StringStart | TokenKind::InterpolatedStart
            ) {
                Self::check_depth(depth + level, token.span)?;
                self.skip_string(depth + level)?;
                continue;
            }
            match token.text {
                "}" if boundary == Hole && level == 0 => return Ok(()),
                "<" if boundary == Type => {
                    level += 1;
                    Self::check_depth(depth + level, token.span)?;
                }
                ">" if boundary == Type => level = level.saturating_sub(1),
                "{" | "(" | "[" if boundary != Hole || token.text == "{" => {
                    level += 1;
                    Self::check_depth(depth + level, token.span)?;
                }
                "}" | ")" | "]" if boundary != Hole || token.text == "}" => {
                    level = level.saturating_sub(1);
                }
                _ => (),
            }
            self.advance()?;
            if level == 0
                && token.text == "}"
                && matches!(boundary, Declaration | Member | Statement | Arm)
            {
                return Ok(());
            }
        }
        self.check_lookahead()
    }

    fn skip_string(&mut self, depth: usize) -> Result<()> {
        let opening = self.current;
        loop {
            let (_, _, delimiter) = self.lexer.string_part(opening)?;
            self.current = delimiter;
            self.advance()?;
            if delimiter.text != "{" {
                return Ok(());
            }
            Self::check_depth(depth + 1, delimiter.span)?;
            self.skip(Boundary::Hole, depth + 1, delimiter.span.end)?;
            if self.current.text != "}" {
                return Err(Diagnostic::new(
                    "E0003",
                    delimiter.span,
                    "插值表达式缺少结束花括号 '}'",
                )
                .into());
            }
        }
    }
}
