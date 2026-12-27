//! Single-token lookahead over the original UTF-8 source.
mod expr;
mod lexer;
#[cfg(test)]
mod tests;

use crate::ast::*;
use crate::diag::Diagnostic;
use lexer::{Lexer, Token};

type Result<T> = std::result::Result<T, Box<Diagnostic>>;

pub fn parse(source: &str) -> std::result::Result<Program, Vec<Diagnostic>> {
    Parser::new(source)
        .and_then(|mut parser| parser.program())
        .map_err(|error| vec![*error])
}

struct Parser<'s> {
    lexer: Lexer<'s>,
    current: Token<'s>,
    previous_end: usize,
}

impl<'s> Parser<'s> {
    fn new(source: &'s str) -> Result<Self> {
        let mut lexer = Lexer::new(source);
        let current = lexer.next()?;
        Ok(Self {
            lexer,
            current,
            previous_end: 0,
        })
    }

    fn advance(&mut self) -> Result<Token<'s>> {
        let token = self.current;
        self.previous_end = token.span.end;
        self.current = self.lexer.next()?;
        Ok(token)
    }

    fn eat(&mut self, text: &str) -> Result<bool> {
        if self.current.text != text {
            return Ok(false);
        }
        self.advance()?;
        Ok(true)
    }

    fn expected(&self, what: &str) -> Box<Diagnostic> {
        let found = if self.current.text.is_empty() {
            "文件末尾"
        } else {
            self.current.text
        };
        Diagnostic::new(
            "E0005",
            self.current.span,
            format!("此处需要{what}，实际为 {found}"),
        )
        .into()
    }

    fn expect(&mut self, text: &str) -> Result<()> {
        if !self.eat(text)? {
            return Err(self.expected(&format!(" '{text}'")));
        }
        Ok(())
    }

    fn since(&self, start: usize) -> Span {
        Span::new(start, self.previous_end)
    }

    fn check_depth(depth: usize, span: Span) -> Result<()> {
        if depth > 64 {
            return Err(Diagnostic::new("E0006", span, "语法嵌套过深，请拆分语句或表达式").into());
        }
        Ok(())
    }

    fn name(&mut self) -> Result<Name> {
        if !is_identifier(self.current.text) {
            return Err(self.expected("标识符"));
        }
        Ok(self.advance()?.name())
    }

    fn program(&mut self) -> Result<Program> {
        let mut types = Vec::new();
        let mut functions = Vec::new();
        while !self.current.text.is_empty() {
            let start = self.current.span.start;
            if matches!(self.current.text, "mutable" | "type") {
                types.push(self.type_decl()?);
            } else {
                let ret = self.type_ref()?;
                let name = self.name()?;
                functions.push(self.function(start, false, ret, name)?);
            }
        }
        Ok(Program { types, functions })
    }

    fn type_ref(&mut self) -> Result<TypeRef> {
        let start = self.current.span.start;
        let ty = match self.current.text {
            "void" => Ty::Void,
            "int" => Ty::Int,
            "bool" => Ty::Bool,
            "string" => Ty::String,
            "StringBuilder" => Ty::Builder,
            "Shared" => {
                self.advance()?;
                self.expect("<")?;
                let inner = self.name()?;
                self.expect(">")?;
                let ty = Ty::Shared(inner.text, self.eat("?")?);
                return Ok(TypeRef {
                    ty,
                    span: self.since(start),
                });
            }
            text if is_identifier(text) => Ty::Named(text.into()),
            _ => return Err(self.expected("类型名")),
        };
        self.advance()?;
        Ok(TypeRef {
            ty,
            span: self.since(start),
        })
    }

    fn type_decl(&mut self) -> Result<TypeDecl> {
        let start = self.current.span.start;
        let mutable = self.eat("mutable")?;
        self.expect("type")?;
        let name = self.name()?;
        self.expect("{")?;
        let mut fields = Vec::new();
        let mut methods = Vec::new();
        while !self.eat("}")? {
            if self.current.text.is_empty() {
                return Err(self.expected(" '}'"));
            }
            let member_start = self.current.span.start;
            let mutable = self.eat("mut")?;
            let ty = self.type_ref()?;
            let name = self.name()?;
            if self.current.text == "(" {
                methods.push(self.function(member_start, mutable, ty, name)?);
            } else {
                self.expect(";")?;
                fields.push(Field { name, mutable, ty });
            }
        }
        Ok(TypeDecl {
            name,
            mutable,
            fields,
            methods,
            span: self.since(start),
        })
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

    fn function(
        &mut self,
        start: usize,
        mutable: bool,
        ret: TypeRef,
        name: Name,
    ) -> Result<Function> {
        let params = self.list("(", ")", |p| {
            Ok(Param {
                mode: p.mode()?,
                ty: p.type_ref()?,
                name: p.name()?,
            })
        })?;
        let body = self.block(0)?;
        Ok(Function {
            name,
            mutable,
            params,
            ret,
            body,
            span: self.since(start),
        })
    }

    fn list<T>(
        &mut self,
        open: &str,
        close: &str,
        mut item: impl FnMut(&mut Self) -> Result<T>,
    ) -> Result<Vec<T>> {
        self.expect(open)?;
        let mut items = Vec::new();
        if !self.eat(close)? {
            loop {
                items.push(item(self)?);
                if !self.eat(",")? {
                    break;
                }
            }
            self.expect(close)?;
        }
        Ok(items)
    }

    fn block(&mut self, depth: usize) -> Result<Block> {
        self.expect("{")?;
        let mut body = Vec::new();
        while !self.eat("}")? {
            if self.current.text.is_empty() {
                return Err(self.expected(" '}'"));
            }
            body.push(self.statement(depth + 1)?);
        }
        Ok(body)
    }

    fn statement(&mut self, depth: usize) -> Result<Stmt> {
        Self::check_depth(depth, self.current.span)?;
        let start = self.current.span.start;
        let kind = match self.current.text {
            "{" => StmtKind::Block(self.block(depth)?),
            "if" => self.if_statement(depth)?,
            "while" => {
                self.advance()?;
                self.expect("(")?;
                let condition = self.expression(depth)?;
                self.expect(")")?;
                StmtKind::While {
                    condition,
                    body: self.block(depth)?,
                }
            }
            _ => {
                let kind = self.simple_statement(depth)?;
                self.expect(";")?;
                kind
            }
        };
        Ok(Stmt {
            kind,
            span: self.since(start),
        })
    }

    fn if_statement(&mut self, depth: usize) -> Result<StmtKind> {
        self.advance()?;
        self.expect("(")?;
        let binding = if self.eat("let")? {
            let name = self.name()?;
            self.expect("=")?;
            Some(name)
        } else {
            None
        };
        let condition = self.expression(depth)?;
        self.expect(")")?;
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

    fn simple_statement(&mut self, depth: usize) -> Result<StmtKind> {
        if matches!(self.current.text, "let" | "var") {
            let mutable = self.advance()?.text == "var";
            let name = self.name()?;
            self.expect("=")?;
            return Ok(StmtKind::Bind {
                mutable,
                name,
                init: self.expression(depth)?,
            });
        }
        if self.eat("return")? {
            return Ok(StmtKind::Return(if self.current.text == ";" {
                None
            } else {
                Some(self.expression(depth)?)
            }));
        }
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
            value: self.expression(depth)?,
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
fn is_identifier(text: &str) -> bool {
    matches!(
        text.as_bytes().first(),
        Some(b'a'..=b'z' | b'A'..=b'Z' | b'_')
    ) && !matches!(
        text,
        "type"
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
