//! Single-token lookahead over the original UTF-8 source.
mod expr;
pub mod lexer;
#[cfg(test)]
mod tests;

use crate::ast::*;
use crate::diag::Diagnostic;
use lexer::{Lexer, Token, TokenKind};

type Result<T> = std::result::Result<T, Box<Diagnostic>>;

pub fn parse(source: &str) -> std::result::Result<Program, Vec<Diagnostic>> {
    parse_file(source, 0)
}

pub fn parse_file(source: &str, file: FileId) -> std::result::Result<Program, Vec<Diagnostic>> {
    Parser::new(source, file)
        .and_then(|mut parser| parser.program())
        .map_err(|error| vec![*error])
}

struct Parser<'s> {
    lexer: Lexer<'s>,
    current: Token<'s>,
    previous_end: usize,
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
            deepest: 0,
        })
    }

    fn advance(&mut self) -> Result<Token<'s>> {
        let token = self.current;
        self.previous_end = token.span.end;
        self.current = self.lexer.next_token()?;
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
        Span::at(self.current.span.file, start, self.previous_end)
    }

    fn check_depth(depth: usize, span: Span) -> Result<()> {
        if depth > 64 {
            return Err(Diagnostic::new("E0006", span, "语法嵌套过深，请拆分语句或表达式").into());
        }
        Ok(())
    }

    fn identifier(&mut self) -> Result<Token<'s>> {
        if !is_identifier(self.current) {
            let mut error = self.expected("标识符");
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

    fn program(&mut self) -> Result<Program> {
        let mut program = Program::default();
        while self.eat("import")? {
            program.imports.push(self.path()?);
            self.expect(";")?;
        }
        while !self.current.text.is_empty() {
            let start = self.current.span.start;
            let public = self.eat("pub")?;
            match self.current.text {
                "mutable" | "type" => program.types.push(self.type_decl(start, public)?),
                "enum" => program.enums.push(self.enum_decl(start, public)?),
                "import" => return Err(self.expected("顶层声明，import 必须在所有声明之前")),
                _ => {
                    let ret = self.type_ref()?;
                    let name = self.name()?;
                    program
                        .functions
                        .push(self.function(start, public, None, ret, name)?);
                }
            }
        }
        Ok(program)
    }

    fn enum_decl(&mut self, start: usize, public: bool) -> Result<EnumDecl> {
        self.advance()?;
        let name = self.name()?;
        let variants = self.braced_items(|p| {
            let name = p.name()?;
            let payload = if p.eat("(")? {
                let ty = p.type_ref()?;
                p.expect(")")?;
                Some(ty)
            } else {
                None
            };
            Ok(Variant { name, payload })
        })?;
        Ok(EnumDecl {
            public,
            name,
            variants,
            span: self.since(start),
        })
    }

    fn type_ref(&mut self) -> Result<TypeRef> {
        let start = self.current.span.start;
        let ty = match self.current.text {
            "void" => Ty::Void,
            "int" => Ty::Int,
            "byte" => Ty::Byte,
            "char" => Ty::Char,
            "bool" => Ty::Bool,
            "string" => Ty::String,
            "StringBuilder" => Ty::Builder,
            "StringView" => Ty::View,
            "Shared" => {
                self.advance()?;
                self.expect("<")?;
                let inner = self.path()?;
                self.expect(">")?;
                let ty = Ty::Shared(inner.text, self.eat("?")?);
                return Ok(TypeRef {
                    ty,
                    span: self.since(start),
                });
            }
            _ if is_identifier(self.current) => {
                let name = self.path()?;
                return Ok(TypeRef {
                    ty: Ty::Named(name.text),
                    span: name.span,
                });
            }
            _ => return Err(self.expected("类型名")),
        };
        self.advance()?;
        Ok(TypeRef {
            ty,
            span: self.since(start),
        })
    }

    fn type_decl(&mut self, start: usize, public: bool) -> Result<TypeDecl> {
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
                methods.push(self.function(member_start, public, Some(mutable), ty, name)?);
            } else {
                self.expect(";")?;
                fields.push(Field { name, mutable, ty });
            }
        }
        Ok(TypeDecl {
            public,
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
        public: bool,
        receiver_mut: Option<bool>,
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
        let throws = if self.eat("throws")? {
            let ty = self.type_ref()?;
            if self.eat(",")? || self.eat("throws")? {
                let second = self.type_ref()?;
                return Err(
                    Diagnostic::new("E0802", second.span, "函数只能声明一种错误类型")
                        .related(ty.span, "first_error_type")
                        .suggest("combine_errors", "用具名枚举组合不同来源的错误")
                        .into(),
                );
            }
            Some(ty)
        } else {
            None
        };
        let external = receiver_mut.is_none() && self.eat(";")?;
        let body = if external { Vec::new() } else { self.block(0)? };
        Ok(Function {
            public,
            external,
            throws,
            name,
            mutable: receiver_mut.unwrap_or(false),
            params,
            ret,
            body,
            span: self.since(start),
        })
    }

    // Enums and value-producing matches require an item and allow a trailing comma.
    fn braced_items<T>(&mut self, mut item: impl FnMut(&mut Self) -> Result<T>) -> Result<Vec<T>> {
        self.expect("{")?;
        let mut items = Vec::new();
        loop {
            items.push(item(self)?);
            if !self.eat(",")? || self.current.text == "}" {
                self.expect("}")?;
                return Ok(items);
            }
        }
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
        self.deepest = self.deepest.max(depth);
        let start = self.current.span.start;
        // Keep recursive frames small enough for the Windows main thread in debug builds.
        let kind = match self.current.text {
            "{" => self.block(depth).map(StmtKind::Block),
            "if" => self.if_statement(depth),
            "match" => self.match_statement(depth),
            "while" => self.while_statement(depth),
            _ => self.simple_statement(depth),
        }?;
        Ok(Stmt {
            kind,
            span: self.since(start),
        })
    }

    fn while_statement(&mut self, depth: usize) -> Result<StmtKind> {
        self.advance()?;
        self.expect("(")?;
        let condition = self.expression(depth)?;
        self.expect(")")?;
        Ok(StmtKind::While {
            condition,
            body: self.block(depth)?,
        })
    }

    fn match_subject(&mut self, depth: usize, height: &mut usize) -> Result<Expr> {
        self.advance()?;
        self.expect("(")?;
        let subject = self.pratt(depth + 1, 0, height)?;
        self.expect(")")?;
        Ok(subject)
    }

    fn arm<T>(&mut self, body: impl FnOnce(&mut Self) -> Result<T>) -> Result<Arm<T>> {
        let pattern = self.path()?;
        let start = pattern.span.start;
        let binding = if self.eat("(")? {
            let binding = self.name()?;
            self.expect(")")?;
            Some(binding)
        } else {
            None
        };
        self.expect("=>")?;
        Ok(Arm {
            pattern,
            binding,
            body: body(self)?,
            span: self.since(start),
        })
    }

    fn match_statement(&mut self, depth: usize) -> Result<StmtKind> {
        let mut height = 0;
        let subject = self.match_subject(depth, &mut height)?;
        self.deepest = self.deepest.max(depth + height);
        self.expect("{")?;
        let mut arms = Vec::new();
        loop {
            arms.push(self.arm(|p| p.block(depth))?);
            if self.eat("}")? {
                return Ok(StmtKind::Match(subject, arms));
            }
        }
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
        let kind = match self.current.text {
            "let" | "var" => {
                let mutable = self.advance()?.text == "var";
                let name = self.name()?;
                self.expect("=")?;
                self.expression(depth).map(|init| StmtKind::Bind {
                    mutable,
                    name,
                    init,
                })
            }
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
                    self.expression(depth)
                        .map(|value| StmtKind::Return(Some(value)))
                }
            }
            _ => self.expression_statement(depth),
        }?;
        self.expect(";")?;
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
fn is_identifier(token: Token<'_>) -> bool {
    token.kind == TokenKind::Word
        && !matches!(
            token.text,
            "type"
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
