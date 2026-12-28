//! Lower module-qualified references to unique keys before type checking.
//! '$' cannot occur in a source identifier. Keep '.' for methods and variants.
use super::*;

#[derive(Clone, Copy)]
struct Decl {
    site: Span,
    public: bool,
}

type Declarations = BTreeMap<String, Decl>;

fn key(sources: &Sources, file: FileId, name: &str) -> String {
    let module = &sources.files[file].module;
    if file == 0 && standard(module).is_none() {
        name.into()
    } else {
        format!("{}${name}", module.replace('.', "$"))
    }
}

fn builtin(s: &str) -> bool {
    matches!(
        s,
        "int"
            | "bool"
            | "void"
            | "byte"
            | "char"
            | "string"
            | "StringBuilder"
            | "StringView"
            | "ByteError"
            | "ScalarError"
            | "this"
            | "Shared"
            | "Option"
            | "Some"
            | "None"
            | "List"
            | "ListBuilder"
            | "ListView"
            | "print"
    )
}

pub(super) fn merge(sources: &Sources, units: Vec<Unit>, errors: &mut Vec<Diagnostic>) -> Program {
    let mut table = vec![Declarations::new(); units.len()];
    for (file, unit) in units.iter().enumerate() {
        let mut declare = |name: &Name, public| {
            let qualified = || display_name(&key(sources, file, &name.text));
            if builtin(&name.text) {
                errors.push(Diagnostic::new(
                    "E0101",
                    name.span,
                    format!("不能重定义内置名称 {}，请重命名", qualified()),
                ));
            } else if let Some(&(_, site)) = unit.imports.get(&name.text) {
                errors.push(shadow(name, site));
            } else if let Some(earlier) = table[file].insert(
                name.text.clone(),
                Decl {
                    site: name.span,
                    public,
                },
            ) {
                errors.push(
                    Diagnostic::new("E0101", name.span, format!("重复声明 {}", qualified()))
                        .related(earlier.site, "previous_declaration"),
                );
            }
        };
        for t in &unit.tree.types {
            declare(&t.name, t.public);
        }
        for e in &unit.tree.enums {
            declare(&e.name, e.public);
        }
        for f in &unit.tree.functions {
            declare(&f.name, f.public);
        }
    }
    let mut result = Program::default();
    for (file, Unit { mut tree, imports }) in units.into_iter().enumerate() {
        let mut resolver = Resolver {
            sources,
            table: &table,
            file,
            imports,
            locals: vec![],
            type_params: BTreeMap::new(),
            errors,
        };
        if file == 0 {
            result.imports = tree.imports;
        }
        result.error_decls.extend(tree.error_decls);
        for t in &mut tree.types {
            resolver.parameters(&t.type_params);
            resolver.top(&mut t.name);
            if let Some(site) = t.constructor {
                if !t.public {
                    resolver.errors.push(
                        Diagnostic::new("E0604", site, "只有公开类型才能声明公开构造")
                            .related(t.name.span, "private_declaration"),
                    );
                } else if let Some(field) = t.fields.iter().find(|f| !f.public) {
                    resolver.errors.push(
                        Diagnostic::new("E0604", site, "公开顺序构造要求所有字段公开")
                            .related(field.name.span, "private_field"),
                    );
                }
            }
            for field in &mut t.fields {
                resolver.ty(&mut field.ty, t.public && field.public);
            }
            for m in &mut t.methods {
                if let Some(param) = m.type_params.first() {
                    resolver.errors.push(Diagnostic::new(
                        "E1001",
                        param.span,
                        "方法只能使用所属类型的类型参数",
                    ));
                    // Keep the unsupported declaration local to this method.
                    // Its uses must not resolve to globals named like the
                    // parameter or trigger an unknown-type error at every use.
                    let owner = resolver.type_params.clone();
                    for p in &m.type_params {
                        resolver.type_params.insert(p.text.clone(), p.span);
                    }
                    resolver.function(m, true, t.public && m.public);
                    resolver.type_params = owner;
                } else {
                    resolver.function(m, true, t.public && m.public);
                }
            }
        }
        for e in &mut tree.enums {
            resolver.parameters(&e.type_params);
            resolver.top(&mut e.name);
            for v in &mut e.variants {
                if let Some(payload) = &mut v.payload {
                    resolver.ty(payload, e.public);
                }
            }
        }
        for f in &mut tree.functions {
            resolver.parameters(&f.type_params);
            if file != 0 && f.name.text == "Main" {
                resolver.errors.push(Diagnostic::new(
                    "E0602",
                    f.name.span,
                    "导入模块不能定义 Main",
                ));
            }
            resolver.function(f, false, f.public);
        }
        result.types.extend(tree.types);
        result.enums.extend(tree.enums);
        result.functions.extend(tree.functions);
    }
    result
}

fn shadow(name: &Name, import: Span) -> Diagnostic {
    Diagnostic::new(
        "E0602",
        name.span,
        format!("声明 {} 遮蔽了导入限定名", name.text),
    )
    .related(import, "import")
}

struct Resolver<'a> {
    sources: &'a Sources,
    table: &'a [Declarations],
    file: FileId,
    imports: BTreeMap<String, (FileId, Span)>,
    locals: Vec<String>,
    type_params: BTreeMap<String, Span>,
    errors: &'a mut Vec<Diagnostic>,
}

impl Resolver<'_> {
    fn parameters(&mut self, params: &[Name]) {
        self.type_params.clear();
        for param in params {
            let name = &param.text;
            if builtin(name) {
                self.errors.push(Diagnostic::new(
                    "E1001",
                    param.span,
                    format!("类型参数不能使用内置名称 {name}"),
                ));
            } else if let Some(&(_, site)) = self.imports.get(name) {
                self.errors.push(
                    Diagnostic::new(
                        "E1001",
                        param.span,
                        format!("类型参数 {name} 遮蔽了导入限定名"),
                    )
                    .related(site, "import"),
                );
            } else if let Some(&site) = self.type_params.get(name) {
                self.errors.push(
                    Diagnostic::new("E1001", param.span, format!("重复的类型参数 {name}"))
                        .related(site, "previous_declaration"),
                );
            } else {
                self.type_params.insert(name.clone(), param.span);
            }
        }
    }

    fn top(&self, name: &mut Name) {
        name.text = key(self.sources, self.file, &name.text);
    }

    fn missing_import(&mut self, qualifier: &str, at: Span) {
        self.errors.push(Diagnostic::new(
            "E0601",
            at,
            format!("找不到限定名 {qualifier}，请在当前文件导入对应模块"),
        ));
    }

    fn lookup(&mut self, file: FileId, name: &str, at: Span, exported: bool) -> String {
        if let Some(d) = self.table[file].get(name) {
            if !d.public && (file != self.file || exported) {
                let message = if file == self.file {
                    format!("公开签名不能暴露私有类型 {name}")
                } else {
                    format!("{} 中的 {name} 未公开", self.sources.files[file].module)
                };
                self.errors.push(
                    Diagnostic::new("E0604", at, message).related(d.site, "private_declaration"),
                );
            }
        } else if file != self.file {
            self.errors.push(Diagnostic::new(
                "E0604",
                at,
                format!("{} 没有声明 {name}", self.sources.files[file].module),
            ));
        }
        key(self.sources, file, name)
    }

    fn path(&mut self, raw: &str, at: Span, exported: bool) -> String {
        if let Some((alias, name)) = raw.split_once('.') {
            let Some(&(file, _)) = self.imports.get(alias) else {
                self.missing_import(alias, at);
                return raw.into();
            };
            if name.contains('.') {
                self.errors
                    .push(Diagnostic::new("E0601", at, "不能通过导入模块转引其他模块"));
            }
            self.lookup(file, name, at, exported)
        } else if builtin(raw) {
            raw.into()
        } else {
            self.lookup(self.file, raw, at, exported)
        }
    }

    fn ty(&mut self, r: &mut TypeRef, exported: bool) {
        self.resolve_type(&mut r.ty, r.span, exported);
    }

    fn resolve_type(&mut self, ty: &mut Ty, span: Span, exported: bool) {
        match ty {
            Ty::Named(name) if self.type_params.contains_key(name) => {
                *ty = Ty::Param(std::mem::take(name));
            }
            Ty::Named(name) | Ty::Shared(SharedTarget { name, .. }, _) | Ty::Generic(name, _) => {
                if let Some(&site) = self.type_params.get(name) {
                    self.errors.push(
                        Diagnostic::new(
                            "E1001",
                            span,
                            format!("类型参数 {name} 只能作为值类型使用"),
                        )
                        .related(site, "type_parameter"),
                    );
                    *ty = Ty::Error;
                    return;
                }
                *name = self.path(name, span, exported);
                if let Ty::Generic(_, args) | Ty::Shared(SharedTarget { args, .. }, _) = ty {
                    for arg in args {
                        self.resolve_type(arg, span, exported);
                    }
                }
            }
            Ty::Option(inner) | Ty::List(inner) | Ty::ListBuilder(inner) | Ty::ListView(inner) => {
                self.resolve_type(inner, span, exported);
            }
            _ => {}
        }
    }

    fn type_args(&mut self, args: &mut [TypeRef]) {
        for arg in args {
            self.ty(arg, false);
        }
    }

    fn variant(&mut self, name: &mut Name) {
        if let Some((ty, case)) = name.text.rsplit_once('.') {
            let key = self.path(ty, name.span, false);
            name.text = format!("{key}.{case}");
        }
    }

    fn local(&mut self, name: &Name) {
        if let Some(&(_, site)) = self.imports.get(&name.text) {
            self.errors.push(shadow(name, site));
        }
        self.locals.push(name.text.clone());
    }

    fn function(&mut self, f: &mut Function, method: bool, exported: bool) {
        if !method {
            self.top(&mut f.name);
        }
        self.locals.clear();
        if method {
            self.locals.push("this".into());
        }
        self.ty(&mut f.ret, exported);
        if let Some(t) = &mut f.throws {
            self.ty(t, exported);
        }
        for p in &mut f.params {
            self.ty(&mut p.ty, exported);
            self.local(&p.name);
        }
        if f.external {
            let source = &self.sources.files[self.file];
            if method || Some(source.text.as_str()) != standard(&source.path) || !binding_matches(f)
            {
                self.errors.push(Diagnostic::new(
                    "E0604",
                    f.name.span,
                    "只有受信任标准模块中经验证的私有函数可省略函数体",
                ));
            }
        }
        self.block(&mut f.body, None);
    }

    fn block(&mut self, body: &mut Block, binding: Option<&Name>) {
        let mark = self.locals.len();
        if let Some(name) = binding {
            self.local(name);
        }
        for s in body {
            match &mut s.kind {
                StmtKind::Error | StmtKind::Break | StmtKind::Continue => {}
                StmtKind::Foreach {
                    binding,
                    source,
                    body,
                } => {
                    self.expr(source);
                    self.block(body, Some(binding));
                }
                StmtKind::Destructure { ty, fields, value } => {
                    self.ty(ty, false);
                    self.expr(value);
                    for (_, name) in fields {
                        if name.text != "_" {
                            self.local(name);
                        }
                    }
                }
                StmtKind::Bind { name, init, .. } => {
                    self.expr(init);
                    self.local(name);
                }
                StmtKind::Assign { target, value, .. } => {
                    self.expr(target);
                    self.expr(value);
                }
                StmtKind::Return(Some(e))
                | StmtKind::Yield(e)
                | StmtKind::Throw(e)
                | StmtKind::Expr(e) => self.expr(e),
                StmtKind::Return(None) => {}
                StmtKind::If {
                    binding,
                    condition,
                    then_block,
                    else_block,
                } => {
                    self.expr(condition);
                    self.block(then_block, binding.as_ref());
                    self.block(else_block, None);
                }
                StmtKind::While { condition, body } => {
                    self.expr(condition);
                    self.block(body, None);
                }
                StmtKind::Block(b) => self.block(b, None),
                StmtKind::Match(e, arms) => {
                    self.expr(e);
                    for arm in arms {
                        self.variant(&mut arm.pattern);
                        self.type_args(&mut arm.type_args);
                        self.block(&mut arm.body, arm.binding.as_ref());
                    }
                }
            }
        }
        self.locals.truncate(mark);
    }

    fn expr(&mut self, e: &mut Expr) {
        use ExprKind::*;
        match &mut e.kind {
            Name(n) => {
                if !self.locals.contains(&n.text) && !builtin(&n.text) {
                    // Do not accidentally resolve an undeclared name in a dependency
                    // against the unprefixed globals of the root.
                    self.top(n);
                }
            }
            Member(base, member) => {
                if let Name(alias) = &base.kind {
                    if let Some(&(file, _)) = self.imports.get(&alias.text) {
                        member.text = self.lookup(file, &member.text, member.span, false);
                        e.kind = Name(member.clone());
                        return;
                    }
                    if !self.locals.contains(&alias.text)
                        && !builtin(&alias.text)
                        && !self.table[self.file].contains_key(&alias.text)
                    {
                        self.missing_import(&alias.text, alias.span);
                    }
                }
                self.expr(base);
            }
            Call(callee, args) => {
                self.expr(callee);
                for a in args {
                    self.expr(&mut a.expr);
                }
            }
            SharedGeneric(name, types, args) => {
                name.text = self.path(&name.text, name.span, false);
                self.type_args(types);
                for a in args {
                    self.expr(&mut a.expr);
                }
            }
            Shared(name, args) => {
                name.text = self.path(&name.text, name.span, false);
                for a in args {
                    self.expr(&mut a.expr);
                }
            }
            Generic(base, args) => {
                self.expr(base);
                self.type_args(args);
            }
            Unary(_, arg) | Move(arg) | FromEnd(arg) | OptionalMember(arg, _) => self.expr(arg),
            Binary(_, left, right) | Index(left, right) => {
                self.expr(left);
                self.expr(right);
            }
            Slice(base, start, end) => {
                self.expr(base);
                for bound in start.iter_mut().chain(end) {
                    self.expr(bound);
                }
            }
            Interpolate(parts) | List(parts) => {
                for part in parts {
                    self.expr(part);
                }
            }
            With(base, fields) => {
                self.expr(base);
                for (_, value) in fields {
                    self.expr(value);
                }
            }
            Block(body) => self.block(body, None),
            Match(value, arms) => {
                self.expr(value);
                for arm in arms {
                    self.variant(&mut arm.pattern);
                    self.type_args(&mut arm.type_args);
                    let mark = self.locals.len();
                    if let Some(n) = &arm.binding {
                        self.local(n);
                    }
                    self.expr(&mut arm.body);
                    self.locals.truncate(mark);
                }
            }
            Try(call, mapping) => {
                self.expr(call);
                if let Some(name) = mapping {
                    self.variant(name);
                }
            }
            Error | Int(_) | Bool(_) | Byte(_) | Char(_) | String(_) | Null => {}
        }
    }
}

fn binding_matches(f: &Function) -> bool {
    if f.name.text == "std$identity$RawNext" {
        return !f.public
            && !f.mutable
            && f.params.is_empty()
            && f.ret.ty == Ty::Int
            && f.throws.is_none();
    }
    let (ret, err, text) = match f.name.text.as_str() {
        "std$io$RawRead" => (Ty::String, "std$io$InputError", false),
        "std$io$RawWrite" | "std$io$RawWriteErrorLine" => (Ty::Void, "std$io$OutputError", true),
        "std$io$RawFlush" => (Ty::Void, "std$io$OutputError", false),
        _ => return false,
    };
    !f.public
        && !f.mutable
        && f.ret.ty == ret
        && f.throws
            .as_ref()
            .is_some_and(|t| t.ty == Ty::Named(err.into()))
        && if text {
            matches!(f.params.as_slice(), [p] if p.mode == Mode::Read && p.ty.ty == Ty::String)
        } else {
            f.params.is_empty()
        }
}
