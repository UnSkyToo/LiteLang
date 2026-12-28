use super::*;

#[derive(Clone, Copy, PartialEq)]
enum FunctionKind {
    Free,
    Method,
    Contract,
}

impl Parser<'_> {
    pub(super) fn program(&mut self, program: &mut Program) -> Result<()> {
        let mut imports = true;
        while self.current.kind != TokenKind::Eof {
            let start = self.current.span.start;
            let checkpoint = self.diagnostics.len();
            let result = if imports && self.current.text == "import" {
                self.import(program)
            } else {
                imports = false;
                self.declaration(program, start)
            };
            if let Err(error) = result {
                let span = self.discard(error, start, Boundary::Declaration, 0, checkpoint)?;
                program.error_decls.push(span);
            }
        }
        self.check_lookahead()
    }

    fn import(&mut self, program: &mut Program) -> Result<()> {
        self.advance()?;
        let path = self.path()?;
        let alias = if self.eat("as")? {
            Some(self.name()?)
        } else {
            None
        };
        if self.starts_declaration() || self.current.kind == TokenKind::Eof {
            self.need(";", false)?;
        } else {
            self.expect(";")?;
        }
        if let Some(alias) = alias {
            program.aliases.insert(path.span, alias);
        }
        program.imports.push(path);
        Ok(())
    }

    fn declaration(&mut self, program: &mut Program, start: usize) -> Result<()> {
        let public = self.eat("pub")?;
        let key = self.key_modifier() && self.eat("key")?;
        match self.current.text {
            "unique" | "mutable" | "type" => {
                program.types.push(self.type_decl(start, public, key)?)
            }
            "enum" => program.enums.push(self.enum_decl(start, public, key)?),
            "interface" => program.interfaces.push(self.interface(start, public)?),
            _ if is_identifier(self.current) => {
                let ret = self.type_ref(1)?;
                let name = self.name()?;
                program.functions.push(self.function(
                    start,
                    public,
                    false,
                    ret,
                    name,
                    FunctionKind::Free,
                )?);
            }
            _ => {
                let mut d = self.expected("declaration");
                if self.current.text == "import" {
                    d.message = "import 必须在所有声明之前，且不能用 pub 修饰".into();
                }
                return Err(d);
            }
        }
        Ok(())
    }

    fn interface(&mut self, start: usize, public: bool) -> Result<Interface> {
        self.advance()?;
        let name = self.name()?;
        let (type_params, _) = self.type_params(false)?;
        let constraints = self.constraints()?;
        self.expect("{")?;
        let mut methods = Vec::new();
        let checkpoint = self.diagnostics.len();
        while !self.eat("}")? {
            if self.current.kind == TokenKind::Eof || self.declaration_keyword() {
                self.need("}", false)?;
                break;
            }
            let first = self.current;
            let cursor = self.lexer.clone();
            let previous = self.previous_end;
            let errors = self.diagnostics.len();
            match self.contract_method(first.span.start) {
                Ok(method) => methods.push(method),
                Err(error) => {
                    // With no closing brace after a complete function body, the
                    // signature can belong to the next top-level declaration.
                    // Roll back only an otherwise clean, non-mut signature.
                    let possible_function = is_identifier(first)
                        && self.current.text == "{"
                        && error.expected == [";"]
                        && self.diagnostics.len() == errors;
                    self.discard(error, first.span.start, Boundary::Member, 1, errors)?;
                    if possible_function
                        && self.pending.is_none()
                        && (self.current.kind == TokenKind::Eof || self.declaration_keyword())
                    {
                        self.diagnostics.truncate(errors);
                        self.lexer = cursor;
                        self.current = first;
                        self.previous_end = previous;
                        self.need("}", false)?;
                        break;
                    }
                }
            }
        }
        if methods.is_empty() {
            self.reject_empty(checkpoint)?;
        }
        Ok(Interface {
            name,
            type_params,
            constraints,
            public,
            methods,
            span: self.since(start),
        })
    }

    fn contract_method(&mut self, start: usize) -> Result<Function> {
        let mutable = self.eat("mut")?;
        let ret = self.type_ref(1)?;
        let name = self.name()?;
        self.function(start, true, mutable, ret, name, FunctionKind::Contract)
    }

    fn enum_decl(&mut self, start: usize, public: bool, key: bool) -> Result<EnumDecl> {
        self.advance()?;
        let name = self.name()?;
        let (type_params, _) = self.type_params(false)?;
        let constraints = self.constraints()?;
        let variants = self.braced_items(|p| {
            let name = p.name()?;
            let payload = if p.eat("(")? {
                let ty = p.type_slot(1)?;
                p.need(")", false)?;
                Some(ty)
            } else {
                None
            };
            Ok(Variant { name, payload })
        })?;
        Ok(EnumDecl {
            key,
            constraints,
            type_params,
            public,
            name,
            variants,
            span: self.since(start),
        })
    }

    fn type_params(&mut self, allow_borrow: bool) -> Result<(Vec<Name>, Vec<Name>)> {
        let mut params = vec![];
        let mut borrowed = vec![];
        if self.eat("<")? {
            loop {
                // A bare "borrow" is still a legal parameter name.
                let modifier = if self.current.text == "borrow"
                    && self.lexer.clone().next_token().is_ok_and(is_identifier)
                {
                    Some(self.advance()?.span)
                } else {
                    None
                };
                let name = self.name()?;
                if let Some(keyword) = modifier {
                    if allow_borrow {
                        borrowed.push(Name {
                            text: name.text.clone(),
                            span: self.since(keyword.start),
                        });
                    } else {
                        let mut d = Diagnostic::new(
                            "E1503",
                            keyword,
                            "只有顶层函数和具体类型的方法可以声明 borrow 类型参数",
                        );
                        d.skipped = Some(keyword);
                        d.recovery = Some("synchronize");
                        self.report(Box::new(d))?;
                    }
                }
                params.push(name);
                if !self.eat(",")? {
                    break;
                }
            }
            self.expect(">")?;
        }
        Ok((params, borrowed))
    }

    fn interface_refs(&mut self) -> Result<Vec<InterfaceRef>> {
        let mut refs = Vec::new();
        loop {
            let name = self.path()?;
            let args = self.type_args(0)?;
            refs.push(InterfaceRef {
                full_span: self.since(name.span.start),
                name,
                args,
            });
            if !self.eat(",")? {
                return Ok(refs);
            }
        }
    }

    fn constraints(&mut self) -> Result<Vec<Constraint>> {
        let mut constraints = Vec::new();
        while self.current.text == "where" {
            let start = self.advance()?.span.start;
            let parameter = self.name()?;
            self.expect(":")?;
            let bounds = self.interface_refs()?;
            constraints.push(Constraint {
                parameter,
                bounds,
                span: self.since(start),
            });
        }
        Ok(constraints)
    }

    pub(super) fn type_args(&mut self, depth: usize) -> Result<Vec<TypeRef>> {
        let mut args = vec![];
        if self.eat("<")? {
            loop {
                args.push(self.type_slot(depth + 1)?);
                if !self.eat(",")? {
                    break;
                }
            }
            self.expect(">")?;
        }
        Ok(args)
    }

    pub(super) fn type_slot(&mut self, depth: usize) -> Result<TypeRef> {
        if matches!(
            self.current.text,
            ">" | "," | ")" | "{" | ";" | "=" | "->" | ""
        ) {
            return Ok(TypeRef {
                ty: Ty::Error,
                span: self.gap("type")?,
            });
        }
        let start = self.current.span.start;
        let checkpoint = self.diagnostics.len();
        match self.type_ref(depth) {
            Ok(ty) => Ok(ty),
            Err(error) => Ok(TypeRef {
                ty: Ty::Error,
                span: self.discard(error, start, Boundary::Type, depth, checkpoint)?,
            }),
        }
    }

    pub(super) fn type_ref(&mut self, depth: usize) -> Result<TypeRef> {
        Self::check_depth(depth, self.current.span)?;
        if !is_identifier(self.current) {
            return Err(self.expected("type"));
        }
        if let Some(mode) = probe::function_mode(self.current, &self.lexer) {
            return self.function_type(depth, mode);
        }
        let name = self.path()?;
        let args = self.type_args(depth)?;
        let optional = self.eat("?")?;
        let ty = if name.text == "Shared"
            && let [
                TypeRef {
                    ty: Ty::Named(inner),
                    ..
                },
            ] = args.as_slice()
        {
            Ty::Shared(inner.as_str().into(), optional)
        } else if name.text == "Shared"
            && let [
                TypeRef {
                    ty: Ty::Generic(inner, types),
                    ..
                },
            ] = args.as_slice()
        {
            Ty::Shared(
                SharedTarget {
                    name: inner.clone(),
                    args: types.clone(),
                },
                optional,
            )
        } else {
            let base = applied_type(name.text, args);
            if optional {
                Ty::Option(Box::new(base))
            } else {
                base
            }
        };
        Ok(TypeRef {
            ty,
            span: self.since(name.span.start),
        })
    }

    fn function_type(&mut self, depth: usize, mode: FnMode) -> Result<TypeRef> {
        let start = self.current.span.start;
        if mode != FnMode::Plain {
            self.expect("borrow")?;
            if mode == FnMode::BorrowMut {
                self.expect("mut")?;
            }
        }
        self.expect("fn")?;
        self.expect("(")?;
        let mut params = Vec::new();
        if !matches!(self.current.text, ")" | "->") {
            loop {
                let mode = self.mode()?;
                let start = self.current.span.start;
                let checkpoint = self.diagnostics.len();
                let mut ty = self.type_slot(depth + 1)?.ty;
                if is_identifier(self.current) || matches!(self.current.text, "move" | "mut") {
                    // Without a separator there is no reliable parameter
                    // boundary. Recover this slot up to the next comma or ')'.
                    self.discard(
                        self.expected(","),
                        start,
                        Boundary::Type,
                        depth + 1,
                        checkpoint,
                    )?;
                    ty = Ty::Error;
                }
                params.push((mode, ty));
                if !self.eat(",")? {
                    break;
                }
            }
        }
        self.need(")", false)?;
        self.expect("->")?;
        let ret = self.type_slot(depth + 1)?.ty;
        let throws = if self.eat("throws")? {
            Some(self.type_slot(depth + 1)?.ty)
        } else {
            None
        };
        Ok(TypeRef {
            ty: Ty::Function(Box::new(FnType {
                mode,
                params,
                ret,
                throws,
            })),
            span: self.since(start),
        })
    }

    fn type_decl(&mut self, start: usize, public: bool, key: bool) -> Result<TypeDecl> {
        let unique = self.eat("unique")?;
        let mutable = self.eat("mutable")?;
        self.expect("type")?;
        let name = self.name()?;
        let (type_params, _) = self.type_params(false)?;
        let implements = if self.eat(":")? {
            self.interface_refs()?
        } else {
            Vec::new()
        };
        let constraints = self.constraints()?;
        self.expect("{")?;
        let mut fields = Vec::new();
        let mut methods = Vec::new();
        let mut constructor = None;
        while !self.eat("}")? {
            if self.current.kind == TokenKind::Eof {
                self.need("}", false)?;
                break;
            }
            let member_start = self.current.span.start;
            let public = self.eat("pub")?;
            if public
                && self.current.text == "constructor"
                && self.lexer.clone().next_token().is_ok_and(|t| t.text == ";")
            {
                self.advance()?;
                self.expect(";")?;
                let at = self.since(member_start);
                if let Some(first) = constructor {
                    let mut error = Diagnostic::new("E1201", at, "不能重复公开顺序构造")
                        .related(first, "first_constructor");
                    error.recovery = Some("synchronize");
                    error.skipped = Some(at);
                    self.report(Box::new(error))?;
                } else {
                    constructor = Some(at);
                }
                continue;
            }
            let mutable = self.eat("mut")?;
            if !is_identifier(self.current) {
                self.synchronize(self.expected("member"), member_start, Boundary::Member, 1)?;
                continue;
            }
            let ty = self.type_ref(1)?;
            let name = self.name()?;
            if matches!(self.current.text, "(" | "<") {
                methods.push(self.function(
                    member_start,
                    public,
                    mutable,
                    ty,
                    name,
                    FunctionKind::Method,
                )?);
            } else {
                self.need(";", false)?;
                fields.push(Field {
                    public,
                    name,
                    mutable,
                    ty,
                    span: self.since(member_start),
                });
            }
        }
        Ok(TypeDecl {
            key,
            implements,
            constraints,
            public,
            unique,
            name,
            mutable,
            type_params,
            constructor,
            fields,
            methods,
            span: self.since(start),
        })
    }

    fn parameters(&mut self) -> Result<(Vec<Param>, Vec<Span>)> {
        let mut params = vec![];
        let mut rejected = vec![];
        while !matches!(
            self.current.text,
            "" | ")" | "}" | "]" | "{" | ";" | "throws"
        ) {
            let start = self.current.span.start;
            let checkpoint = self.diagnostics.len();
            match self.parameter() {
                Ok(param) => params.push(param),
                Err(error) => {
                    rejected.push(self.discard(
                        error,
                        start,
                        Boundary::Parameter,
                        1,
                        checkpoint,
                    )?);
                }
            }
            if self.eat(",")? {
                if self.current.text == ")" {
                    let at = self.current.span.start;
                    rejected.push(self.synchronize(
                        self.expected("type"),
                        at,
                        Boundary::Parameter,
                        1,
                    )?);
                }
                continue;
            }
            if is_identifier(self.current) || matches!(self.current.text, "move" | "mut") {
                self.need(",", false)?;
                continue;
            }
            break;
        }
        self.need(")", false)?;
        Ok((params, rejected))
    }

    fn parameter(&mut self) -> Result<Param> {
        Ok(Param {
            mode: self.mode()?,
            ty: self.type_ref(1)?,
            name: self.name()?,
        })
    }

    fn function(
        &mut self,
        start: usize,
        public: bool,
        mutable: bool,
        ret: TypeRef,
        name: Name,
        kind: FunctionKind,
    ) -> Result<Function> {
        // Preserve the entire signature even for an interface method whose
        // own parameters will be rejected by the declaration checker.
        let (type_params, borrowed) = self.type_params(true)?;
        // Recover a signature with a missing opening parenthesis, but do not
        // reinterpret fields or bodies as contracts.
        if kind == FunctionKind::Contract && !matches!(self.current.text, ";" | "<" | "{") {
            self.need("(", false)?;
        } else {
            self.expect("(")?;
        }
        let (params, error_params) = self.parameters()?;
        let throws = if self.eat("throws")? {
            let ty = self.type_slot(1)?;
            if self.eat(",")? || self.eat("throws")? {
                let second = self.type_ref(1)?;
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
        let constraints = self.constraints()?;
        let external = kind == FunctionKind::Free && self.eat(";")?;
        let body = if kind == FunctionKind::Contract {
            if self.current.text == "{" {
                return Err(self.expected(";"));
            }
            self.need(";", false)?;
            Vec::new()
        } else if external {
            Vec::new()
        } else {
            self.block(0)?
        };
        Ok(Function {
            borrowed,
            constraints,
            error_params,
            public,
            type_params,
            external,
            throws,
            name,
            mutable,
            params,
            ret,
            body,
            span: self.since(start),
        })
    }

    pub(super) fn braced_items<T>(
        &mut self,
        mut item: impl FnMut(&mut Self) -> Result<T>,
    ) -> Result<Vec<T>> {
        self.expect("{")?;
        let mut items = Vec::new();
        loop {
            items.push(item(self)?);
            if !self.eat(",")? {
                if is_identifier(self.current) {
                    self.need(",", false)?;
                    continue;
                }
                break;
            }
            if self.current.text == "}" {
                break;
            }
        }
        self.need("}", false)?;
        Ok(items)
    }
}

pub(super) fn applied_type(name: String, args: Vec<TypeRef>) -> Ty {
    if !args.is_empty() {
        return Ty::applied(&name, args.into_iter().map(|t| t.ty).collect());
    }
    match name.as_str() {
        "void" => Ty::Void,
        "int" => Ty::Int,
        "byte" => Ty::Byte,
        "char" => Ty::Char,
        "bool" => Ty::Bool,
        "string" => Ty::String,
        "StringBuilder" => Ty::Builder,
        "StringView" => Ty::View,
        _ => Ty::Named(name),
    }
}
