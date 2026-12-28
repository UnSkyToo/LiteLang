use super::*;

impl Tree<'_> {
    pub(super) fn file(&mut self, program: &Program) -> Result<()> {
        enum Decl<'a> {
            Import(&'a Name),
            Enum(&'a EnumDecl),
            Type(&'a TypeDecl),
            Function(&'a Function),
            Error(Span),
        }
        // Program separates declarations by kind. Merge by original byte offset.
        let mut items = Vec::new();
        items.extend(
            program
                .imports
                .iter()
                .map(|n| (n.span.start, Decl::Import(n))),
        );
        items.extend(program.enums.iter().map(|e| (e.span.start, Decl::Enum(e))));
        items.extend(program.types.iter().map(|t| (t.span.start, Decl::Type(t))));
        items.extend(
            program
                .functions
                .iter()
                .map(|f| (f.span.start, Decl::Function(f))),
        );
        items.extend(
            program
                .error_decls
                .iter()
                .map(|&s| (s.start, Decl::Error(s))),
        );
        items.sort_by_key(|(start, _)| *start);
        let end = self.source.len();
        self.node("root", "File", Span::new(0, end), items.len(), Plain)?;
        let mut previous = 0;
        for (_, item) in items {
            previous = match item {
                Decl::Import(path) => {
                    let start = self
                        .tokens(previous, path.span.start)
                        .find(|t| t.text == "import")
                        .map_or(path.span.start, |t| t.span.start);
                    let end = self.closed(path.span.end, end, ";");
                    self.node(
                        "import",
                        "Import",
                        Span::new(start, end),
                        0,
                        Text(&path.text),
                    )?;
                    end
                }
                Decl::Enum(e) => {
                    self.enumeration(e)?;
                    e.span.end
                }
                Decl::Type(t) => {
                    self.type_decl(t)?;
                    t.span.end
                }
                Decl::Function(f) => {
                    self.function("decl", f)?;
                    f.span.end
                }
                Decl::Error(s) => {
                    let import = self
                        .tokens(s.start, s.end)
                        .next()
                        .is_some_and(|t| t.text == "import");
                    self.error(if import { "import" } else { "decl" }, "ErrorDecl", s)?;
                    s.end
                }
            };
        }
        Ok(())
    }

    fn heading(&mut self, name: &Name, params: &[Name]) -> Result<()> {
        self.name("name", name)?;
        for param in params {
            self.name("type_param", param)?;
        }
        Ok(())
    }

    fn enumeration(&mut self, e: &EnumDecl) -> Result<()> {
        self.node(
            "decl",
            "EnumDecl",
            e.span,
            1 + e.type_params.len() + e.variants.len(),
            Flags(&[("pub", e.public)]),
        )?;
        self.heading(&e.name, &e.type_params)?;
        for variant in &e.variants {
            let name = &variant.name;
            let end = variant.payload.as_ref().map_or(name.span.end, |ty| {
                self.closed(ty.span.end, e.span.end, ")")
            });
            self.node(
                "variant",
                "Variant",
                Span::new(name.span.start, end),
                1 + variant.payload.is_some() as usize,
                Plain,
            )?;
            self.name("name", name)?;
            if let Some(ty) = &variant.payload {
                self.ty("payload", ty)?;
            }
        }
        Ok(())
    }

    fn type_decl(&mut self, ty: &TypeDecl) -> Result<()> {
        enum Member<'a> {
            Field(&'a Field),
            Method(&'a Function),
            Constructor,
        }
        let mut members = Vec::new();
        members.extend(ty.fields.iter().map(|f| (f.span, Member::Field(f))));
        members.extend(ty.methods.iter().map(|f| (f.span, Member::Method(f))));
        if let Some(span) = ty.constructor {
            members.push((span, Member::Constructor));
        }
        members.sort_by_key(|(span, _)| span.start);
        self.node(
            "decl",
            "TypeDecl",
            ty.span,
            1 + ty.type_params.len() + members.len(),
            Flags(&[
                ("pub", ty.public),
                ("unique", ty.unique),
                ("mutable", ty.mutable),
            ]),
        )?;
        self.heading(&ty.name, &ty.type_params)?;
        for (span, member) in members {
            match member {
                Member::Field(field) => {
                    self.node(
                        "member",
                        "Field",
                        span,
                        2,
                        Flags(&[("pub", field.public), ("mut", field.mutable)]),
                    )?;
                    self.ty("type", &field.ty)?;
                    self.name("name", &field.name)?;
                }
                Member::Method(f) => self.function("member", f)?,
                Member::Constructor => {
                    self.node("member", "Constructor", span, 0, Flags(&[("pub", true)]))?
                }
            }
        }
        Ok(())
    }

    fn function(&mut self, role: &str, f: &Function) -> Result<()> {
        let children = 2
            + f.type_params.len()
            + f.error_params.len()
            + f.params.len()
            + f.throws.is_some() as usize
            + usize::from(!f.external);
        self.node(
            role,
            "Function",
            f.span,
            children,
            Flags(&[("pub", f.public), ("mut", f.mutable)]),
        )?;
        self.ty("return", &f.ret)?;
        self.heading(&f.name, &f.type_params)?;
        let mut after = f.type_params.last().unwrap_or(&f.name).span.end;
        let mut gaps = f.error_params.iter().peekable();
        for param in &f.params {
            while let Some(&&site) = gaps.peek()
                && site.start <= param.ty.span.start
            {
                self.error("param", "ErrorType", site)?;
                gaps.next();
                after = site.end;
            }
            let mut start = param.ty.span.start;
            if param.mode != Mode::Read
                && let Some(mode) = self.tokens(after, start).last()
                && matches!(mode.text, "mut" | "move")
            {
                start = mode.span.start;
            }
            after = param.name.span.end;
            self.node(
                "param",
                "Parameter",
                Span::new(start, after),
                2,
                Passing(param.mode),
            )?;
            self.ty("type", &param.ty)?;
            self.name("name", &param.name)?;
        }
        for &site in gaps {
            self.error("param", "ErrorType", site)?;
            after = site.end;
        }
        if let Some(throws) = &f.throws {
            self.ty("throws", throws)?;
            after = throws.span.end;
        }
        if !f.external {
            let span = self.block_span(after, f.span.end, &f.body);
            self.block("body", span, &f.body)?;
        }
        Ok(())
    }
}
