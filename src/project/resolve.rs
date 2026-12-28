//! Lower module-qualified references to unique keys before type checking.
//! '$' cannot occur in a source identifier. Keep '.' for methods and variants.
use super::*;

#[derive(Clone, Copy)]
struct Decl {
    site: Span,
    public: bool,
}

#[derive(Default)]
struct Module {
    declarations: BTreeMap<String, Decl>,
    damaged: bool,
}

fn key(root: &str, module: &str, name: &str) -> String {
    if module == root && standard(module).is_none() {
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
            | "Dictionary"
            | "DictionaryBuilder"
            | "Set"
            | "SetBuilder"
            | "KeyValuePair"
            | "InsertResult"
            | "Equatable"
            | "Key"
            | "print"
    )
}

fn declarations<'a>(
    sources: &'a Sources,
    units: &[(FileId, Unit)],
    root: &str,
    errors: &mut Vec<Diagnostic>,
) -> BTreeMap<&'a str, Module> {
    let mut table = BTreeMap::<&str, Module>::new();
    // File IDs already follow the snapshot's stable module and path order.
    // Declaration kinds are stored separately, so restore source order here.
    for (file, unit) in units {
        let module = sources.files[*file].module.as_str();
        let tree = &unit.tree;
        let symbols = table.entry(module).or_default();
        symbols.damaged |= !tree.error_decls.is_empty();
        let scope = &mut symbols.declarations;
        let mut headers = tree
            .types
            .iter()
            .map(|t| (&t.name, t.public))
            .chain(tree.enums.iter().map(|e| (&e.name, e.public)))
            .chain(tree.interfaces.iter().map(|i| (&i.name, i.public)))
            .chain(tree.functions.iter().map(|f| (&f.name, f.public)))
            .collect::<Vec<_>>();
        headers.sort_by_key(|(name, _)| name.span);
        for (name, public) in headers {
            let qualified = || display_name(&key(root, module, &name.text));
            if builtin(&name.text) {
                errors.push(Diagnostic::new(
                    "E0101",
                    name.span,
                    format!("不能重定义内置名称 {}，请重命名", qualified()),
                ));
            } else if let Some(earlier) = scope.get(&name.text) {
                errors.push(
                    Diagnostic::new("E0101", name.span, format!("重复声明 {}", qualified()))
                        .related(earlier.site, "previous_declaration"),
                );
            } else {
                scope.insert(
                    name.text.clone(),
                    Decl {
                        site: name.span,
                        public,
                    },
                );
            }
        }
    }
    for d in errors
        .iter()
        .filter(|d| d.code.starts_with("E00") || d.recovery.is_some())
    {
        if let Some(source) = sources.files.get(d.primary.file)
            && let Some(module) = table.get_mut(source.module.as_str())
        {
            module.damaged = true;
        }
    }
    table
}

pub(super) fn merge(
    sources: &Sources,
    units: Vec<(FileId, Unit)>,
    root: &str,
    errors: &mut Vec<Diagnostic>,
) -> Program {
    let table = declarations(sources, &units, root, errors);
    let skipped = tokens::skipped(errors);
    let mut result = Program::default();
    result.modules.extend(
        sources
            .files
            .iter()
            .enumerate()
            .map(|(id, f)| (id, f.module.clone())),
    );
    for (file, unit) in units {
        let Unit {
            mut tree,
            mut imports,
            embedded,
        } = unit;
        let source = &sources.files[file];
        let module = source.module.as_str();
        imports.retain(|alias, (_, site)| {
            if builtin(alias) {
                errors.push(Diagnostic::new(
                    "E0602",
                    *site,
                    format!("导入限定名不能使用内置名称 {alias}"),
                ));
                false
            } else if let Some(decl) = table[module].declarations.get(alias) {
                errors.push(
                    Diagnostic::new("E0602", *site, format!("导入限定名 {alias} 与模块声明冲突"))
                        .related(decl.site, "previous_declaration"),
                );
                false
            } else {
                true
            }
        });
        let mut resolver = Resolver {
            root,
            module,
            text: &source.text,
            skipped: &skipped,
            embedded,
            table: &table,
            imports: &imports,
            locals: vec![],
            type_params: BTreeMap::new(),
            errors,
        };
        if module == root {
            result.imports.extend(tree.imports);
        }
        result.aliases.extend(tree.aliases);
        result.error_decls.extend(tree.error_decls);
        for i in &mut tree.interfaces {
            resolver.top(&mut i.name);
            resolver.parameters(&i.type_params);
            resolver.constraints(&mut i.constraints, i.public);
            for m in &mut i.methods {
                resolver.method(m, i.public);
            }
        }
        for t in &mut tree.types {
            resolver.parameters(&t.type_params);
            resolver.top(&mut t.name);
            resolver.bounds(&mut t.implements, t.public);
            resolver.constraints(&mut t.constraints, t.public);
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
                resolver.method(m, t.public && m.public);
            }
        }
        for e in &mut tree.enums {
            resolver.parameters(&e.type_params);
            resolver.top(&mut e.name);
            resolver.constraints(&mut e.constraints, e.public);
            for v in &mut e.variants {
                if let Some(payload) = &mut v.payload {
                    resolver.ty(payload, e.public);
                }
            }
        }
        for f in &mut tree.functions {
            resolver.parameters(&f.type_params);
            if module != root && f.name.text == "Main" {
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
        result.interfaces.extend(tree.interfaces);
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
    root: &'a str,
    module: &'a str,
    text: &'a str,
    skipped: &'a [Span],
    embedded: bool,
    table: &'a BTreeMap<&'a str, Module>,
    imports: &'a Imports,
    locals: Vec<String>,
    type_params: BTreeMap<String, Span>,
    errors: &'a mut Vec<Diagnostic>,
}

impl Resolver<'_> {
    fn parameters(&mut self, params: &[Name]) {
        self.type_params.clear();
        self.extend_parameters(params);
    }

    fn extend_parameters(&mut self, params: &[Name]) {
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

    fn method(&mut self, method: &mut Function, exported: bool) {
        self.extend_parameters(&method.type_params);
        self.function(method, true, exported);
        for param in &method.type_params {
            // A rejected shadow did not replace the owner's entry.
            if self.type_params.get(&param.text) == Some(&param.span) {
                self.type_params.remove(&param.text);
            }
        }
    }

    fn top(&self, name: &mut Name) {
        name.text = key(self.root, self.module, &name.text);
    }

    fn missing_import(&mut self, qualifier: &str, at: Span) {
        self.errors.push(Diagnostic::new(
            "E0601",
            at,
            format!("找不到限定名 {qualifier}，请在当前文件导入对应模块"),
        ));
    }

    fn lookup(&mut self, module: &str, name: &str, at: Span, exported: bool) -> String {
        let resolved = key(self.root, module, name);
        // Missing modules already have a diagnostic on the import. A broken
        // declaration in an existing module can also hide a valid export.
        let Some(scope) = self.table.get(module) else {
            return resolved;
        };
        if let Some(d) = scope.declarations.get(name) {
            if !d.public && (module != self.module || exported) {
                let message = if module == self.module {
                    format!("公开签名不能暴露私有类型 {name}")
                } else {
                    format!("{module} 中的 {name} 未公开")
                };
                self.errors.push(
                    Diagnostic::new("E0604", at, message).related(d.site, "private_declaration"),
                );
            }
        } else if module != self.module && !scope.damaged {
            self.errors.push(Diagnostic::new(
                "E0604",
                at,
                format!("{module} 没有声明 {name}"),
            ));
        }
        resolved
    }

    fn path(&mut self, raw: &str, at: Span, exported: bool) -> String {
        if let Some((alias, name)) = raw.split_once('.') {
            let Some((module, _)) = self.imports.get(alias) else {
                self.missing_import(
                    alias,
                    Span {
                        end: at.start + alias.len(),
                        ..at
                    },
                );
                return raw.into();
            };
            if name.contains('.') {
                self.errors
                    .push(Diagnostic::new("E0601", at, "不能通过导入模块转引其他模块"));
                return raw.into();
            }
            self.lookup(
                module,
                name,
                Span {
                    start: at.end.saturating_sub(name.len()),
                    ..at
                },
                exported,
            )
        } else if builtin(raw) {
            raw.into()
        } else {
            self.lookup(self.module, raw, at, exported)
        }
    }

    fn bounds(&mut self, bounds: &mut [InterfaceRef], exported: bool) {
        for bound in bounds {
            if let Some(&site) = self.type_params.get(&bound.text) {
                self.errors.push(
                    Diagnostic::new("E1502", bound.span, "类型参数不能作为接口约束")
                        .related(site, "type_parameter"),
                );
            } else {
                bound.text = self.path(&bound.text, bound.span, exported);
            }
            for arg in &mut bound.args {
                self.ty(arg, exported);
            }
        }
    }

    fn constraints(&mut self, constraints: &mut [Constraint], exported: bool) {
        for clause in constraints {
            self.bounds(&mut clause.bounds, exported);
        }
    }

    fn ty(&mut self, r: &mut TypeRef, exported: bool) {
        let mut sites = TypeSites::new(self.text, r.span, self.skipped);
        self.resolve_type(&mut r.ty, &mut sites, exported);
    }

    fn resolve_type(&mut self, ty: &mut Ty, sites: &mut TypeSites<'_>, exported: bool) {
        match ty {
            Ty::Function(signature) => {
                sites.path("fn");
                for (_, param) in &mut signature.params {
                    self.resolve_type(param, sites, exported);
                }
                self.resolve_type(&mut signature.ret, sites, exported);
                if let Some(error) = &mut signature.throws {
                    self.resolve_type(error, sites, exported);
                }
            }
            Ty::Named(name) if self.type_params.contains_key(name) => {
                sites.path(name);
                *ty = Ty::Param(std::mem::take(name));
            }
            Ty::Named(name) | Ty::Shared(SharedTarget { name, .. }, _) | Ty::Generic(name, _) => {
                let span = sites.path(name);
                let parameter = self.type_params.get(name).copied();
                if let Some(site) = parameter {
                    self.errors.push(
                        Diagnostic::new(
                            "E1001",
                            span,
                            format!("类型参数 {name} 只能作为值类型使用"),
                        )
                        .related(site, "type_parameter"),
                    );
                } else {
                    *name = self.path(name, span, exported);
                }
                // Even for an invalid T<...>, resolve the independent children
                // and advance the cursor past them before visiting siblings.
                if let Ty::Generic(_, args) | Ty::Shared(SharedTarget { args, .. }, _) = ty {
                    for arg in args {
                        self.resolve_type(arg, sites, exported);
                    }
                }
                if parameter.is_some() {
                    *ty = Ty::Error;
                }
            }
            Ty::Option(inner) | Ty::List(inner) | Ty::ListBuilder(inner) | Ty::ListView(inner) => {
                self.resolve_type(inner, sites, exported);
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
            let site = TypeSites::new(self.text, name.span, self.skipped).path(ty);
            let key = self.path(ty, site, false);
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
        self.constraints(&mut f.constraints, exported);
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
        if f.external
            && (method
                || !self.embedded
                || !(binding_matches(f) || crate::platform::binding(f).is_some()))
        {
            self.errors.push(Diagnostic::new(
                "E0604",
                f.name.span,
                "只有受信任标准模块中经验证的私有函数可省略函数体",
            ));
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
                StmtKind::Bind {
                    name,
                    annotation,
                    init,
                    ..
                } => {
                    if let Some(ty) = annotation {
                        self.ty(ty, false);
                    }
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
            Lambda(lambda) => {
                // Captures refer to existing locals. Do not introduce bindings
                // for them or let parameters escape into the next argument.
                let mark = self.locals.len();
                for param in &lambda.params {
                    self.local(&param.name);
                }
                match &mut lambda.body {
                    LambdaBody::Expr(value) => self.expr(value),
                    LambdaBody::Block(body, _) => self.block(body, None),
                }
                self.locals.truncate(mark);
            }
            Name(n) => {
                if !self.locals.contains(&n.text) && !builtin(&n.text) {
                    // Do not accidentally resolve an undeclared name in a dependency
                    // against the unprefixed globals of the root.
                    self.top(n);
                }
            }
            Member(base, member) => {
                // Only imports establish module qualifiers. A missing value
                // is diagnosed at the base, with its member blocked on it.
                if let Name(alias) = &base.kind
                    && let Some((module, _)) = self.imports.get(&alias.text)
                {
                    member.text = self.lookup(module, &member.text, member.span, false);
                    e.kind = Name(member.clone());
                    return;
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
            Unary(_, arg) | Move(arg) | FromEnd(arg) | OptionalMember(arg, _) | Spread(arg) => {
                self.expr(arg)
            }
            Binary(_, left, right) | Index(left, right) | Pair(left, right) => {
                self.expr(left);
                self.expr(right);
            }
            Slice(base, start, end) => {
                self.expr(base);
                for bound in start.iter_mut().chain(end) {
                    self.expr(bound);
                }
            }
            Collection(_, types, parts) => {
                self.type_args(types);
                for part in parts {
                    self.expr(part);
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

/// Only the outer TypeRef retains a span. Consume the paths still present in
/// its Ty in source order, skipping sugar and trivia with the original lexer.
/// The same cursor handles the type before a generic enum pattern's case.
struct TypeSites<'a> {
    tokens: tokens::Tokens<'a>,
    span: Span,
}

impl<'a> TypeSites<'a> {
    fn new(text: &'a str, span: Span, skipped: &'a [Span]) -> Self {
        Self {
            tokens: tokens::Tokens::new(text, span, skipped),
            span,
        }
    }

    fn path(&mut self, name: &str) -> Span {
        let mut site = self.span;
        for (i, segment) in name.split('.').enumerate() {
            let Some(token) = self.tokens.find(|token| token.text == segment) else {
                return self.span;
            };
            if i == 0 {
                site.start = token.span.start;
            }
            site.end = token.span.end;
        }
        site
    }
}

fn binding_matches(f: &Function) -> bool {
    if !f.type_params.is_empty()
        || !f.borrowed.is_empty()
        || !f.constraints.is_empty()
        || !f.error_params.is_empty()
        || !f.body.is_empty()
    {
        return false;
    }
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
