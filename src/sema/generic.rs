//! Parameters are symbolic until the caller supplies a complete substitution.
//! Argument inference never uses the destination type of the call.
use super::*;

pub(super) fn parts(ty: &Ty) -> Option<(&str, &[Ty])> {
    match ty {
        Ty::Named(n) => Some((n, &[])),
        Ty::Generic(n, args) => Some((n, args)),
        _ => None,
    }
}

pub(super) fn applied(name: &str, args: Vec<Ty>) -> Ty {
    if args.is_empty() {
        Ty::Named(name.into())
    } else {
        Ty::applied(name, args)
    }
}

impl<'a> Symbols<'a> {
    pub(super) fn borrowed_param(&self, ty: &Ty) -> Option<&'a Name> {
        let Ty::Param(n) = ty else {
            return None;
        };
        self.borrowed.iter().copied().find(|p| p.text == *n)
    }

    pub(super) fn reject_capture(&self, ty: &Ty, at: Span, errors: &mut Vec<Diagnostic>) -> bool {
        let Some(p) = self.borrowed_param(ty) else {
            return false;
        };
        errors.push(
            Diagnostic::new(
                "E1503",
                at,
                format!("借用参数 {ty} 只能在本次调用中访问或转借，不能保存、移交或返回"),
            )
            .related(p.span, "borrow_parameter"),
        );
        true
    }

    pub(super) fn unique(&self, ty: &Ty) -> bool {
        matches!(ty, Ty::Builder | Ty::ListBuilder(_))
            || matches!(ty.table(), Some((_, _, true)))
            || parts(ty).is_some_and(|(n, _)| self.types.get(n).is_some_and(|t| t.unique))
    }

    pub(super) fn arity(&self, name: &str) -> Option<usize> {
        match name {
            "Dictionary" | "DictionaryBuilder" => Some(2),
            "Set" | "SetBuilder" => Some(1),
            "Option" | "List" | "ListBuilder" | "ListView" | "Shared" => Some(1),
            _ => self
                .types
                .get(name)
                .map(|t| t.type_params.len())
                .or_else(|| self.enums.get(name).map(|e| e.type_params.len())),
        }
    }

    // Layout validation has already checked every field (including private
    // ones) and enum payload before any body is visited. Thus immutability
    // of a nominal value reduces to its declaration and actual arguments.
    pub(super) fn storable(&self, ty: &Ty) -> bool {
        match ty {
            Ty::Bool | Ty::String | Ty::Char | Ty::Int | Ty::Byte => true,
            Ty::Param(_) => self.borrowed_param(ty).is_none(),
            Ty::List(t) | Ty::Option(t) => self.storable(t),
            _ if let Some((key, value, builder)) = ty.table() => {
                !builder
                    && self.storable(key)
                    && self.supports(key, "Key")
                    && value.is_none_or(|v| self.storable(v))
            }
            Ty::Named(n) | Ty::Generic(n, _) => {
                let (_, args) = parts(ty).unwrap();
                (self.enums.contains_key(n.as_str())
                    || self
                        .types
                        .get(n.as_str())
                        .is_some_and(|t| !t.mutable && !t.unique))
                    && self.arity(n) == Some(args.len())
                    && args.iter().all(|t| self.storable(t))
            }
            _ => false,
        }
    }

    pub(super) fn constraint(&self, ty: &Ty, at: Span, errors: &mut Vec<Diagnostic>) -> bool {
        if let Ty::Function(sig) = ty {
            errors.push(Diagnostic::new(
                if sig.mode == FnMode::Plain {
                    "E1701"
                } else {
                    "E1703"
                },
                at,
                "函数值不能作为普通类型实参或存入容器",
            ));
            return false;
        }
        if self.reject_capture(ty, at, errors) {
            return false;
        }
        let before = errors.len();
        match ty {
            Ty::Option(t) | Ty::List(t) | Ty::ListBuilder(t) | Ty::ListView(t) => {
                self.constraint(t, at, errors);
            }
            Ty::Named(n) | Ty::Generic(n, _) => {
                if self.interface_value(n, at, errors) {
                    return false;
                }
                for arg in generic::parts(ty).unwrap().1 {
                    self.constraint(arg, at, errors);
                }
                self.applied_bounds(ty, at, errors);
            }
            _ => {}
        }
        if errors.len() != before {
            return false;
        }
        if self.storable(ty) {
            return true;
        }
        if *ty != Ty::Error {
            let mut d = Diagnostic::new(
                "E1001",
                at,
                format!("类型实参必须能独立保存、按值复制且深度不可变，实际为 {ty}"),
            );
            d.actual_type = Some(ty.to_string());
            if let Some((name, _)) = parts(ty)
                && let Some(t) = self.types.get(name)
            {
                d = d.related(t.name.span, "type_declaration");
            }
            errors.push(d);
        }
        false
    }
}

// Match only the same outer constructor. Ordinary argument checking will
// diagnose concrete mismatches after substitution, with the full actual type.
fn unify(
    pattern: &Ty,
    actual: &Ty,
    formals: &[Name],
    bindings: &mut HashMap<String, (Ty, Span)>,
    at: Span,
) -> Result<(), Box<Diagnostic>> {
    match (pattern, actual) {
        (_, Ty::Error) => (),
        (Ty::Param(n), ty) if formals.iter().any(|p| p.text == *n) => {
            if let Some((first, site)) = bindings.get(n) {
                if first != ty {
                    let mut d = mismatch("E1002", at, first, ty).related(*site, "first_inference");
                    d.message =
                        format!("类型参数 {n} 同时推导为 {first} 和 {ty}，请显式指定类型实参");
                    return Err(Box::new(d));
                }
            } else {
                bindings.insert(n.clone(), (ty.clone(), at));
            }
        }
        (Ty::Option(x), Ty::Option(y))
        | (Ty::List(x), Ty::List(y))
        | (Ty::ListView(x), Ty::ListView(y))
        | (Ty::ListBuilder(x), Ty::ListBuilder(y)) => unify(x, y, formals, bindings, at)?,
        (Ty::Function(x), Ty::Function(y)) if x.params.len() == y.params.len() => {
            for ((_, a), (_, b)) in x.params.iter().zip(&y.params) {
                unify(a, b, formals, bindings, at)?;
            }
            unify(&x.ret, &y.ret, formals, bindings, at)?;
            if let (Some(a), Some(b)) = (&x.throws, &y.throws) {
                unify(a, b, formals, bindings, at)?;
            }
        }
        (Ty::Generic(n, xs), Ty::Generic(m, ys)) if n == m => {
            for (x, y) in xs.iter().zip(ys) {
                unify(x, y, formals, bindings, at)?;
            }
        }
        _ => (),
    }
    Ok(())
}

// Only infer method formals. Owner arguments may themselves be parameters
// with the same spelling as a method formal in the caller.
fn mentions_parameter(ty: &Ty, formals: &[Name]) -> bool {
    let mentions = |t: &Ty| mentions_parameter(t, formals);
    match ty {
        Ty::Param(n) => formals.iter().any(|p| p.text == *n),
        Ty::Function(sig) => {
            sig.params.iter().any(|(_, t)| mentions(t))
                || mentions(&sig.ret)
                || sig.throws.as_ref().is_some_and(mentions)
        }
        Ty::Generic(_, args) => args.iter().any(mentions),
        Ty::Option(t) | Ty::List(t) | Ty::ListBuilder(t) | Ty::ListView(t) => mentions(t),
        _ => false,
    }
}

// An untyped literal explicitly asks for context. A damaged or unresolved
// operand, on the other hand, already has its own root diagnostic.
pub(super) fn needs_context(expr: &Expr) -> bool {
    match &expr.kind {
        ExprKind::Lambda(_) => true,
        ExprKind::Name(n) => n.text == "None",
        ExprKind::List(items) => items.iter().all(needs_context),
        ExprKind::Collection(_, refs, items) => refs.is_empty() && items.iter().all(needs_context),
        ExprKind::Pair(k, v) => needs_context(k) || needs_context(v),
        ExprKind::Call(callee, args) if matches!(&callee.kind, ExprKind::Name(n) if n.text == "Some") =>
        {
            matches!(args.as_slice(), [arg] if arg.mode == Mode::Read && needs_context(&arg.expr))
        }
        _ => false,
    }
}

// The same expansion limit applies to signatures, bounds and body calls.
pub(super) fn substitute(pattern: &Ty, params: &[Name], args: &[Ty]) -> Option<Ty> {
    if params.is_empty() {
        return Some(pattern.clone());
    }
    let mut work = vec![(pattern, 1, true)];
    let mut nodes = 0;
    while let Some((mut ty, depth, mut open)) = work.pop() {
        nodes += 1;
        if depth > 64 || nodes > 16384 {
            return None;
        }
        if open
            && let Ty::Param(n) = ty
            && let Some(i) = params.iter().position(|p| p.text == *n)
            && let Some(actual) = args.get(i)
        {
            // An argument may itself be a parameter of the caller.
            ty = actual;
            open = false;
        }
        match ty {
            Ty::Function(sig) => {
                work.extend(sig.params.iter().map(|(_, t)| (t, depth + 1, open)));
                work.push((&sig.ret, depth + 1, open));
                if let Some(error) = &sig.throws {
                    work.push((error, depth + 1, open));
                }
            }
            Ty::Generic(_, ts) | Ty::Shared(SharedTarget { args: ts, .. }, _) => {
                work.extend(ts.iter().map(|t| (t, depth + 1, open)))
            }
            Ty::Option(t) | Ty::List(t) | Ty::ListBuilder(t) | Ty::ListView(t) => {
                work.push((t, depth + 1, open))
            }
            _ => {}
        }
    }
    Some(pattern.substitute(params, args))
}

impl Checker<'_, '_> {
    // A short, acyclic program can double the size of a type at every call
    // (Pair<T,T>). Check the same bounds as the native planner before making
    // the substituted tree, even in an unused declaration.
    pub(super) fn instantiate(
        &mut self,
        at: Span,
        pattern: &Ty,
        params: &[Name],
        args: &[Ty],
    ) -> Ty {
        substitute(pattern, params, args).unwrap_or_else(|| {
            self.error("E1003", at, "替换类型参数后类型嵌套过深或展开过大");
            Ty::Error
        })
    }

    pub(super) fn type_arguments(
        &mut self,
        at: Span,
        expected: usize,
        refs: &[TypeRef],
    ) -> Option<Vec<Ty>> {
        if refs.len() != expected {
            self.error(
                "E1001",
                at,
                format!("需要 {expected} 个类型实参，实际为 {} 个", refs.len()),
            );
            return None;
        }
        let mut valid = true;
        for r in refs {
            valid &= self.symbols.constraint(&r.ty, r.span, self.errors);
        }
        valid.then(|| refs.iter().map(|r| r.ty.clone()).collect())
    }

    // Probe without committing loans, diagnostics, flow edges, or facts. A
    // later operand may give an earlier None or [] its type, but its effects
    // must still occur later. Memoize nested probes to avoid exponential work.
    pub(super) fn argument_type(&mut self, expr: &Expr) -> Ty {
        // Most arguments require no speculative checker or local copies.
        match &expr.kind {
            ExprKind::Name(n) if let Some(i) = self.index(n) => {
                return self.locals[i].value.ty.clone();
            }
            ExprKind::Int(_) => return Ty::Int,
            ExprKind::Bool(_) => return Ty::Bool,
            ExprKind::Char(_) => return Ty::Char,
            ExprKind::Byte(_) => return Ty::Byte,
            ExprKind::String(_) | ExprKind::Interpolate(_) => return Ty::String,
            ExprKind::List(items) if items.is_empty() => return Ty::Error,
            _ => {}
        }
        if let Some(ty) = self.extra.inferred.get(&expr.span) {
            return ty.clone();
        }
        let mut facts = Facts::default();
        let mut errors = vec![];
        let mut probe = Checker {
            symbols: self.symbols,
            function: self.function,
            function_name: self.function_name.clone(),
            facts: &mut facts,
            errors: &mut errors,
            locals: self.locals.clone(),
            scope: self.scope,
            flow: Flow::new(),
            loans: vec![],
            loops: Default::default(),
            yields: vec![],
            call_sites: HashMap::new(),
            extra: std::mem::take(&mut self.extra),
        };
        let ty = probe.expr(expr).ty;
        self.extra = probe.extra;
        self.extra.inferred.insert(expr.span, ty.clone());
        ty
    }

    fn infer(&mut self, span: Span, f: &Function, args: &[Arg]) -> Option<Vec<(Ty, Span)>> {
        let mut bindings = HashMap::new();
        let mut valid = true;
        let mut blocked = args.len() != f.params.len();
        for (p, a) in f.params.iter().zip(args) {
            if !mentions_parameter(&p.ty.ty, &f.type_params) || needs_context(&a.expr) {
                continue;
            }
            let ty = self.argument_type(&a.expr);
            blocked |= ty == Ty::Error;
            if let Err(d) = unify(&p.ty.ty, &ty, &f.type_params, &mut bindings, a.expr.span) {
                self.errors.push(*d);
                valid = false;
            }
        }
        // A missing type argument does not invalidate substitutions for
        // independent formal parameters. Retain a requirement only if every
        // parameter it names was solved without conflicting input.
        if valid && !blocked && bindings.len() < f.type_params.len() {
            let mut params = Vec::new();
            let mut solved = Vec::new();
            let mut missing = Vec::new();
            for param in &f.type_params {
                if let Some((ty, _)) = bindings.get(&param.text) {
                    params.push(param.clone());
                    solved.push(ty.clone());
                } else {
                    missing.push(param.clone());
                }
            }
            for (p, a) in f.params.iter().zip(args) {
                if !mentions_parameter(&p.ty.ty, &missing)
                    && let Some(ty) = substitute(&p.ty.ty, &params, &solved)
                {
                    self.facts.expected.insert(a.expr.span, ty);
                }
            }
        }
        let mut types = vec![];
        for param in &f.type_params {
            let Some((ty, at)) = bindings.remove(&param.text) else {
                if blocked {
                    valid = false;
                    continue;
                }
                self.errors.push(
                    Diagnostic::new(
                        "E1002",
                        span,
                        format!(
                            "不能从实参推导 {} 的类型参数 {}，请在函数名后写全类型实参",
                            display_name(&f.name.text),
                            param.text
                        ),
                    )
                    .related(param.span, "type_parameter"),
                );
                valid = false;
                continue;
            };
            valid &= self.function_argument(f, param, &ty, at);
            types.push((ty, at));
        }
        valid.then_some(types)
    }

    fn function_argument(&mut self, f: &Function, param: &Name, ty: &Ty, at: Span) -> bool {
        if !f.borrowed.iter().any(|p| p.text == param.text) {
            return self.symbols.constraint(ty, at, self.errors);
        }
        if *ty == Ty::Error {
            return false;
        }
        if matches!(ty, Ty::Shared(..) | Ty::Null | Ty::Void | Ty::Function(_)) {
            self.errors.push(
                Diagnostic::new("E1503", at, format!("不能借用 {ty} 作为类型实参"))
                    .related(param.span, "borrow_parameter"),
            );
            return false;
        }
        let before = self.errors.len();
        self.symbols.value_type(
            &TypeRef {
                ty: ty.clone(),
                span: at,
            },
            self.errors,
        );
        self.errors.len() == before
    }

    pub(super) fn function_arguments(
        &mut self,
        site: Span,
        f: &Function,
        refs: &[TypeRef],
        args: &[Arg],
    ) -> Option<Vec<Ty>> {
        self.call_arguments(site, f, refs, args, &[], &[])
            .and_then(|(_, types, valid)| valid.then_some(types))
    }

    // Keep complete substitutions on a failed bound. Argument and return
    // types remain explainable, but call_expected will suppress the edge.
    pub(super) fn call_arguments(
        &mut self,
        site: Span,
        f: &Function,
        refs: &[TypeRef],
        args: &[Arg],
        owner: &[Name],
        receiver: &[Ty],
    ) -> Option<(Vec<Name>, Vec<Ty>, bool)> {
        if owner.len() != receiver.len() {
            return None;
        }
        let bindings = if refs.is_empty() && !f.type_params.is_empty() {
            self.infer(site, f, args)?
        } else {
            if refs.len() != f.type_params.len() {
                self.error(
                    "E1001",
                    site,
                    format!(
                        "需要 {} 个类型实参，实际为 {} 个",
                        f.type_params.len(),
                        refs.len()
                    ),
                );
                return None;
            }
            let mut valid = true;
            for (p, r) in f.type_params.iter().zip(refs) {
                valid &= self.function_argument(f, p, &r.ty, r.span);
            }
            if !valid {
                return None;
            }
            refs.iter().map(|r| (r.ty.clone(), r.span)).collect()
        };
        let params = owner
            .iter()
            .chain(&f.type_params)
            .cloned()
            .collect::<Vec<_>>();
        let mut types = receiver.to_vec();
        let mut sites = vec![site; receiver.len()];
        for (ty, at) in bindings {
            types.push(ty);
            sites.push(at);
        }
        let before = self.errors.len();
        let valid = self.symbols.check_bounds_at(
            &params,
            &f.constraints,
            &types,
            |i| sites[i],
            self.errors,
        );
        for d in &mut self.errors[before..] {
            // On a forwarding call the missing evidence belongs to the
            // caller's environment. Keep the operand which introduced it.
            if d.code == "E1502"
                && d.primary != site
                && sites
                    .iter()
                    .zip(&types)
                    .any(|(at, ty)| *at == d.primary && matches!(ty, Ty::Param(_)))
            {
                d.related.push((d.primary, "type_argument".into()));
                d.primary = site;
            }
            d.related.push((f.name.span, "callee_declaration".into()));
        }
        Some((params, types, valid))
    }
}
