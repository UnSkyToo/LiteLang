//! Recursive descent over UTF-8 byte offsets, with a bounded generic probe.
mod decl;
mod expr;
mod probe;
mod recovery;
use recovery::Boundary;
pub mod lexer;
#[cfg(test)]
mod tests;

use crate::ast::*;
use crate::diag::{Diagnostic, Fix, Parsed};
use lexer::{Lexer, Token, TokenKind};

type Result<T> = std::result::Result<T, Box<Diagnostic>>;

pub fn parse(source: &str) -> std::result::Result<Program, Vec<Diagnostic>> {
    parse_file(source, 0)
}

pub fn parse_file(source: &str, file: FileId) -> std::result::Result<Program, Vec<Diagnostic>> {
    let result = recover(source, file);
    if result.diagnostics.is_empty() {
        Ok(result.program)
    } else {
        Err(result.diagnostics)
    }
}

/// Parse one source snapshot. Trees with diagnostics are for analysis only.
pub fn recover(source: &str, file: FileId) -> Parsed {
    let mut result = Parsed::default();
    let run = Parser::new(source, file).and_then(|mut parser| {
        let status = parser.program(&mut result.program);
        result.diagnostics = parser.diagnostics;
        status
    });
    if let Err(mut error) = run {
        result.stopped = true;
        if result.diagnostics.len() == MAX_ERRORS {
            result.truncated = true;
        } else {
            // A fatal interpolation error can point back to its opening.
            // Provisional recoveries inside it cannot follow the stop event.
            result
                .diagnostics
                .retain(|d| d.primary.start < error.primary.start);
            error.recovery = Some("stop");
            result.diagnostics.push(*error);
        }
    }
    result
        .diagnostics
        .sort_by_key(|d| (d.primary.start, d.code, d.primary.end));
    result
}

const MAX_ERRORS: usize = 100;

struct Parser<'s> {
    lexer: Lexer<'s>,
    current: Token<'s>,
    previous_end: usize,
    // A zero-width child can follow trivia. Parent spans must include it,
    // but delimiter insertions still use the previous real token's end.
    gap_end: usize,
    diagnostics: Vec<Diagnostic>,
    // Read-ahead may fail just beyond a completed declaration.
    pending: Option<Box<Diagnostic>>,
    hole: Option<Span>,
    context: u32,
    // An unmatched call within another delimited expression has no unique repair.
    delimiters: usize,
    calls: usize,
    // Maximum tree depth reached by statements inside a block expression.
    deepest: usize,
}

impl<'s> Parser<'s> {
    fn new(source: &'s str, file: FileId) -> Result<Self> {
        let mut lexer = Lexer::new(source, file);
        let current = lexer.next_token()?;
        Ok(Self {
            lexer,
            current,
            previous_end: 0,
            gap_end: 0,
            diagnostics: Vec::new(),
            pending: None,
            hole: None,
            context: 0,
            delimiters: 0,
            calls: 0,
            deepest: 0,
        })
    }

    fn advance(&mut self) -> Result<Token<'s>> {
        self.check_lookahead()?;
        let token = self.current;
        self.previous_end = token.span.end;
        self.current = match self.lexer.next_token() {
            Ok(next) => next,
            Err(error) => {
                let span = error.primary;
                self.pending = Some(error);
                Token {
                    kind: TokenKind::Eof,
                    text: "",
                    span,
                }
            }
        };
        Ok(token)
    }

    fn eat(&mut self, text: &str) -> Result<bool> {
        if self.current.text != text {
            return Ok(false);
        }
        self.advance()?;
        Ok(true)
    }

    fn expect(&mut self, text: &str) -> Result<()> {
        if !self.eat(text)? {
            return Err(self.expected(text));
        }
        Ok(())
    }

    fn since(&self, start: usize) -> Span {
        Span::at(
            self.current.span.file,
            start,
            self.previous_end.max(self.gap_end).max(start),
        )
    }

    fn check_depth(depth: usize, span: Span) -> Result<()> {
        if depth > 64 {
            return Err(Diagnostic::new("E0006", span, "语法嵌套过深，请拆分语句或表达式").into());
        }
        Ok(())
    }

    fn identifier(&mut self) -> Result<Token<'s>> {
        if !is_identifier(self.current) {
            let mut error = self.expected("identifier");
            if self.current.kind == TokenKind::Word {
                error
                    .suggestions
                    .push(("rename".into(), "此处使用了保留字，请更换名称".into()));
            }
            return Err(error);
        }
        self.advance()
    }

    fn name(&mut self) -> Result<Name> {
        Ok(self.identifier()?.name())
    }

    fn path(&mut self) -> Result<Name> {
        let mut name = self.name()?;
        while self.eat(".")? {
            let part = self.identifier()?;
            name.text.push('.');
            name.text.push_str(part.text);
            name.span.end = part.span.end;
        }
        Ok(name)
    }

    fn mode(&mut self) -> Result<Mode> {
        if self.eat("mut")? {
            Ok(Mode::Mut)
        } else if self.eat("move")? {
            Ok(Mode::Move)
        } else {
            Ok(Mode::Read)
        }
    }

    fn block(&mut self, depth: usize) -> Result<Block> {
        self.expect("{")?;
        let mut body = Vec::new();
        while !self.eat("}")? {
            if self.current.kind == TokenKind::Eof
                || self.current.text == "else"
                || self.starts_declaration()
            {
                self.need("}", false)?;
                break;
            }
            let start = self.current.span.start;
            let delimiters = self.delimiters;
            let checkpoint = self.diagnostics.len();
            match self.statement(depth + 1) {
                Ok(stmt) => body.push(stmt),
                Err(error) => {
                    self.delimiters = delimiters;
                    let span =
                        self.discard(error, start, Boundary::Statement, depth + 1, checkpoint)?;
                    body.push(Stmt {
                        kind: StmtKind::Error,
                        span,
                    });
                }
            }
        }
        Ok(body)
    }

    fn statement(&mut self, depth: usize) -> Result<Stmt> {
        Self::check_depth(depth, self.current.span)?;
        self.deepest = self.deepest.max(depth);
        let start = self.current.span.start;
        // Keep recursive frames small enough for the Windows main thread in debug builds.
        let kind = match self.current.text {
            "{" => self.block(depth).map(StmtKind::Block),
            "if" => self.if_statement(depth),
            "match" => self.match_statement(depth),
            "while" => self.while_statement(depth),
            "foreach" => self.foreach_statement(depth),
            _ => self.simple_statement(depth),
        }?;
        Ok(Stmt {
            kind,
            span: self.since(start),
        })
    }

    fn foreach_statement(&mut self, depth: usize) -> Result<StmtKind> {
        self.advance()?;
        self.expect("(")?;
        self.delimiters += 1;
        self.expect("let")?;
        let binding = self.name()?;
        self.expect("in")?;
        let source = self.expression(depth)?;
        self.delimiters -= 1;
        self.need(")", false)?;
        Ok(StmtKind::Foreach {
            binding,
            source,
            body: self.block(depth)?,
        })
    }

    fn while_statement(&mut self, depth: usize) -> Result<StmtKind> {
        self.advance()?;
        self.expect("(")?;
        self.delimiters += 1;
        let condition = self.expression(depth)?;
        self.delimiters -= 1;
        self.need(")", false)?;
        Ok(StmtKind::While {
            condition,
            body: self.block(depth)?,
        })
    }

    fn match_subject(&mut self, depth: usize, height: &mut usize) -> Result<Expr> {
        self.advance()?;
        self.expect("(")?;
        self.delimiters += 1;
        let subject = self.pratt(depth + 1, 0, height)?;
        self.delimiters -= 1;
        self.need(")", false)?;
        Ok(subject)
    }

    fn arm<T>(
        &mut self,
        depth: usize,
        body: impl FnOnce(&mut Self) -> Result<T>,
    ) -> Result<Arm<T>> {
        let mut pattern = self.path()?;
        let type_args = self.type_args(depth)?;
        if !type_args.is_empty() {
            self.expect(".")?;
            let variant = self.identifier()?;
            pattern.text.push('.');
            pattern.text.push_str(variant.text);
            pattern.span.end = variant.span.end;
        }
        let start = pattern.span.start;
        let binding = if self.eat("(")? {
            let binding = self.name()?;
            self.need(")", false)?;
            Some(binding)
        } else {
            None
        };
        Ok(Arm {
            pattern,
            type_args,
            binding,
            body: body(self)?,
            span: self.since(start),
        })
    }

    fn match_statement(&mut self, depth: usize) -> Result<StmtKind> {
        let mut height = 0;
        let subject = self.match_subject(depth, &mut height)?;
        self.deepest = self.deepest.max(depth + height);
        let arms = self.arms(depth, false, |p| {
            p.expect("=>")?;
            p.block(depth)
        })?;
        Ok(StmtKind::Match(subject, arms))
    }

    fn arms<T>(
        &mut self,
        depth: usize,
        values: bool,
        mut body: impl FnMut(&mut Self) -> Result<T>,
    ) -> Result<Vec<Arm<T>>> {
        self.expect("{")?;
        let mut arms = Vec::new();
        let checkpoint = self.diagnostics.len();
        if self.current.text == "}" {
            self.gap("arm")?;
        }
        while !matches!(self.current.text, "" | "}" | ";" | ")" | "]") {
            let start = self.current.span.start;
            let delimiters = self.delimiters;
            match self.arm(depth, &mut body) {
                Ok(arm) => arms.push(arm),
                Err(error) => {
                    self.delimiters = delimiters;
                    self.synchronize(error, start, Boundary::Arm, depth)?;
                    if self.eat(",")? {
                        continue;
                    }
                    if start == self.current.span.start {
                        break;
                    }
                    continue;
                }
            }
            if values && !self.eat(",")? {
                if !is_identifier(self.current) {
                    break;
                }
                self.need(",", false)?;
            }
        }
        self.need("}", false)?;
        if arms.is_empty() {
            self.reject_empty(checkpoint)?;
        }
        Ok(arms)
    }

    fn if_statement(&mut self, depth: usize) -> Result<StmtKind> {
        self.advance()?;
        self.expect("(")?;
        self.delimiters += 1;
        let binding = if self.eat("let")? {
            let name = self.name()?;
            self.expect("=")?;
            Some(name)
        } else {
            None
        };
        let condition = self.expression(depth)?;
        self.delimiters -= 1;
        self.need(")", false)?;
        let then_block = self.block(depth)?;
        let else_block = if !self.eat("else")? {
            Vec::new()
        } else if self.current.text == "if" {
            vec![self.statement(depth + 1)?]
        } else {
            self.block(depth)?
        };
        Ok(StmtKind::If {
            binding,
            condition,
            then_block,
            else_block,
        })
    }

    fn binding(&mut self, depth: usize) -> Result<StmtKind> {
        let mutable = self.advance()?.text == "var";
        let name = if mutable { self.name()? } else { self.path()? };
        if !mutable && matches!(self.current.text, "<" | "{") {
            let args = self.type_args(depth)?;
            let ty = TypeRef {
                span: self.since(name.span.start),
                ty: decl::applied_type(name.text, args),
            };
            let fields = self.braced_items(|p| {
                let field = p.name()?;
                p.expect(":")?;
                Ok((field, p.name()?))
            })?;
            self.expect("=")?;
            return Ok(StmtKind::Destructure {
                ty,
                fields,
                value: self.move_value(depth)?,
            });
        }
        if name.text.contains('.') {
            return Err(self.expected("{"));
        }
        let annotation = if self.eat(":")? {
            Some(self.type_slot(depth)?)
        } else {
            None
        };
        self.expect("=")?;
        let init = self.move_value(depth)?;
        Ok(StmtKind::Bind {
            mutable,
            name,
            annotation,
            init,
        })
    }

    fn move_value(&mut self, depth: usize) -> Result<Expr> {
        let start = self.current.span.start;
        if !self.eat("move")? {
            return self.expression(depth);
        }
        let value = self.expression(depth + 1)?;
        Ok(Expr {
            span: Span::at(value.span.file, start, value.span.end),
            kind: ExprKind::Move(Box::new(value)),
        })
    }

    fn simple_statement(&mut self, depth: usize) -> Result<StmtKind> {
        let before = self.diagnostics.len();
        let kind = match self.current.text {
            "let" | "var" => self.binding(depth),
            "break" | "continue" => Ok(if self.advance()?.text == "break" {
                StmtKind::Break
            } else {
                StmtKind::Continue
            }),
            "yield" => {
                self.advance()?;
                if self.current.text == ";" {
                    return Err(Diagnostic::new(
                        "E0704",
                        self.current.span,
                        "yield 缺少块表达式的结果值",
                    )
                    .into());
                }
                self.expression(depth).map(StmtKind::Yield)
            }
            "throw" => {
                self.advance()?;
                self.expression(depth).map(StmtKind::Throw)
            }
            "return" => {
                self.advance()?;
                if self.current.text == ";" {
                    Ok(StmtKind::Return(None))
                } else {
                    self.move_value(depth)
                        .map(|value| StmtKind::Return(Some(value)))
                }
            }
            _ if self.starts_value() => self.expression_statement(depth),
            _ => Err(self.expected("statement")),
        }?;
        if self.starts_statement()
            || matches!(self.current.text, "}" | "" | "else")
            || self.starts_declaration()
        {
            let complete = before == self.diagnostics.len();
            self.need(
                ";",
                complete && (self.starts_statement() || self.current.text == "}"),
            )?;
        } else {
            self.expect(";")?;
        }
        Ok(kind)
    }

    fn expression_statement(&mut self, depth: usize) -> Result<StmtKind> {
        let target = self.expression(depth)?;
        let op = match self.current.text {
            "=" => AssignOp::Set,
            "+=" => AssignOp::Add,
            "-=" => AssignOp::Sub,
            _ => return Ok(StmtKind::Expr(target)),
        };
        self.advance()?;
        Ok(StmtKind::Assign {
            target,
            op,
            value: if op == AssignOp::Set {
                self.move_value(depth)?
            } else {
                self.expression(depth)?
            },
        })
    }
}

impl Token<'_> {
    fn name(self) -> Name {
        Name {
            text: self.text.into(),
            span: self.span,
        }
    }
}

// Built-in names (including this and string) pass through to name resolution,
// which diagnoses attempts to redefine them.
fn is_identifier(token: Token<'_>) -> bool {
    token.kind == TokenKind::Word
        && !matches!(
            token.text,
            "type"
                | "interface"
                | "unique"
                | "foreach"
                | "in"
                | "break"
                | "continue"
                | "import"
                | "pub"
                | "enum"
                | "match"
                | "yield"
                | "throws"
                | "throw"
                | "mutable"
                | "mut"
                | "move"
                | "let"
                | "var"
                | "if"
                | "else"
                | "while"
                | "return"
                | "with"
                | "shared"
                | "null"
                | "true"
                | "false"
        )
}
