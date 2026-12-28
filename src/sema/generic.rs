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

impl Symbols<'_> {
    pub(super) fn unique(&self, ty: &Ty) -> bool {
        matches!(ty, Ty::Builder | Ty::ListBuilder(_))
            || parts(ty).is_some_and(|(n, _)| self.types.get(n).is_some_and(|t| t.unique))
    }

    pub(super) fn arity(&self, name: &str) -> Option<usize> {
        match name {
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
            Ty::Bool | Ty::String | Ty::Char | Ty::Int | Ty::Byte | Ty::Param(_) => true,
            Ty::List(t) | Ty::Option(t) => self.storable(t),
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
    bindings: &mut HashMap<String, (Ty, Span)>,
    at: Span,
) -> Result<(), Box<Diagnostic>> {
    match (pattern, actual) {
        (_, Ty::Error) => (),
        (Ty::Param(n), ty) => {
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
        | (Ty::ListBuilder(x), Ty::ListBuilder(y)) => unify(x, y, bindings, at)?,
        (Ty::Generic(n, xs), Ty::Generic(m, ys)) if n == m => {
            for (x, y) in xs.iter().zip(ys) {
                unify(x, y, bindings, at)?;
            }
        }
        _ => (),
    }
    Ok(())
}

fn mentions_parameter(ty: &Ty) -> bool {
    match ty {
        Ty::Param(_) => true,
        Ty::Generic(_, args) => args.iter().any(mentions_parameter),
        Ty::Option(t) | Ty::List(t) | Ty::ListBuilder(t) | Ty::ListView(t) => mentions_parameter(t),
        _ => false,
    }
}

// An untyped literal explicitly asks for context. A damaged or unresolved
// operand, on the other hand, already has its own root diagnostic.
pub(super) fn needs_context(expr: &Expr) -> bool {
    match &expr.kind {
        ExprKind::Name(n) => n.text == "None",
        ExprKind::List(items) => items.iter().all(needs_context),
        ExprKind::Call(callee, args) if matches!(&callee.kind, ExprKind::Name(n) if n.text == "Some") =>
        {
            matches!(args.as_slice(), [arg] if arg.mode == Mode::Read && needs_context(&arg.expr))
        }
        _ => false,
    }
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
        if params.is_empty() {
            return pattern.clone();
        }
        let mut work = vec![(pattern, 1, true)];
        let mut nodes = 0;
        while let Some((mut ty, depth, mut open)) = work.pop() {
            nodes += 1;
            if depth > 64 || nodes > 16384 {
                self.error("E1003", at, "替换类型参数后类型嵌套过深或展开过大");
                return Ty::Error;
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
                Ty::Generic(_, ts) | Ty::Shared(SharedTarget { args: ts, .. }, _) => {
                    work.extend(ts.iter().map(|t| (t, depth + 1, open)))
                }
                Ty::Option(t) | Ty::List(t) | Ty::ListBuilder(t) | Ty::ListView(t) => {
                    work.push((t, depth + 1, open))
                }
                _ => {}
            }
        }
        pattern.substitute(params, args)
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
    fn argument_type(&mut self, expr: &Expr) -> Ty {
        // Most arguments require no speculative checker or local copies.
        match &expr.kind {
            ExprKind::Name(n) => {
                return self
                    .index(n)
                    .map_or(Ty::Error, |i| self.locals[i].value.ty.clone());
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

    pub(super) fn infer(&mut self, span: Span, f: &Function, args: &[Arg]) -> Option<Vec<Ty>> {
        let mut bindings = HashMap::new();
        let mut valid = true;
        let mut blocked = args.len() != f.params.len();
        for (p, a) in f.params.iter().zip(args) {
            if !mentions_parameter(&p.ty.ty) || needs_context(&a.expr) {
                continue;
            }
            let ty = self.argument_type(&a.expr);
            blocked |= ty == Ty::Error;
            if let Err(d) = unify(&p.ty.ty, &ty, &mut bindings, a.expr.span) {
                self.errors.push(*d);
                valid = false;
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
            valid &= self.symbols.constraint(&ty, at, self.errors);
            types.push(ty);
        }
        valid.then_some(types)
    }
}
