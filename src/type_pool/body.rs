use super::*;
use record::Recorder;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct OperandId(BodyId, u32);

impl OperandId {
    pub fn body(self) -> BodyId {
        self.0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Conversion {
    NumericWidening,
    NullableHandle,
    BorrowFunction,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Known,
    Error,
    Blocked,
    Unchecked,
}

#[derive(Debug)]
pub struct Operand {
    pub site: Span,
    name: bool,
    pub mode: Mode,
    pub actual: Option<TypeId>,
    pub expected: Option<TypeId>,
    /// Local type evidence. Use Analysis::operand_status for diagnostics.
    pub status: Status,
}

#[derive(Debug)]
pub struct Call {
    pub callee: Span,
    pub declaration: Option<Span>,
    pub contracts: Vec<Span>,
    pub receiver: Option<TypeId>,
    pub receiver_mode: Option<Mode>,
    pub throws: Option<TypeId>,
    pub indirect: bool,
}

#[derive(Debug)]
pub struct Capture {
    pub site: Span,
    pub definition: Span,
    pub mode: Mode,
    pub ty: Option<TypeId>,
}

#[derive(Debug)]
pub struct Body {
    id: BodyId,
    pub declaration: Span,
    pub span: Span,
    pub parent: Option<BodyId>,
    pub locals: Vec<(Span, TypeId)>,
    pub captures: Vec<Capture>,
    operands: Vec<Operand>,
    calls: BTreeMap<u32, Call>,
    substitutions: BTreeMap<u32, (TypeArgsId, TypeArgsId)>,
    conversions: BTreeMap<u32, Conversion>,
}

impl Body {
    pub fn operands(&self) -> impl Iterator<Item = (OperandId, &Operand)> + Clone {
        self.operands
            .iter()
            .enumerate()
            .map(|(i, v)| (OperandId(self.id, index(i)), v))
    }

    pub fn operand(&self, id: OperandId) -> Option<&Operand> {
        (id.0 == self.id).then_some(())?;
        self.operands.get(id.1 as usize)
    }

    pub fn call(&self, id: OperandId) -> Option<&Call> {
        self.operand(id)?;
        self.calls.get(&id.1)
    }

    /// Owner arguments first, then function arguments. Also available on
    /// address-taking expressions, which do not imply an execution edge.
    pub fn substitution(&self, id: OperandId) -> Option<(TypeArgsId, TypeArgsId)> {
        self.operand(id)?;
        self.substitutions.get(&id.1).copied()
    }

    pub fn conversion(&self, id: OperandId) -> Option<Conversion> {
        self.operand(id)?;
        self.conversions.get(&id.1).copied()
    }
}

impl crate::analysis::Analysis {
    /// Whether the value can be used at this site. Even when this fails,
    /// its independently known actual type and call candidate remain visible.
    pub fn operand_status(&self, target: &str, id: OperandId) -> Option<Status> {
        let v = self.types.body(target, id.body())?.operand(id)?;
        let errors = self.target_diagnostics.get(target)?;
        let mut status = v.status;
        for d in errors {
            // Link policy rejects the target, not the type of an allocation
            // or any operand that consumes its result.
            if d.code == "E0501" {
                continue;
            }
            let s = d.primary;
            if s == v.site {
                return Some(Status::Error);
            }
            if s.file == v.site.file
                && v.site.start <= s.start
                && s.end <= v.site.end
                && status != Status::Error
            {
                // A grouped name has a wider operand span than its token.
                if v.name && d.code == "E0205" {
                    return Some(Status::Error);
                }
                status = Status::Blocked;
            }
        }
        Some(status)
    }

    /// Type after a proven conversion. A known candidate signature alone
    /// cannot turn a failed or unchecked expression into a value.
    pub fn operand_result(&self, target: &str, id: OperandId) -> Option<TypeId> {
        if self.operand_status(target, id)? != Status::Known {
            return None;
        }
        let body = self.types.body(target, id.body())?;
        let v = body.operand(id)?;
        if v.actual == v.expected || v.expected.is_none() {
            v.actual
        } else {
            body.conversion(id)?;
            v.expected
        }
    }
}

impl Recorder<'_, '_> {
    fn start(&mut self, declaration: Span, span: Span, parent: Option<BodyId>) -> BodyId {
        let id = BodyId(self.pool.owner, index(self.pool.bodies.len()));
        self.pool.bodies.push(Body {
            id,
            declaration,
            span,
            parent,
            locals: vec![],
            captures: vec![],
            operands: vec![],
            calls: BTreeMap::new(),
            substitutions: BTreeMap::new(),
            conversions: BTreeMap::new(),
        });
        id
    }

    fn local(&mut self, id: BodyId, name: &Name) {
        if let Some(ty) = self.facts.locals.get(&name.span).and_then(|ty| self.ty(ty)) {
            self.pool.bodies[id.1 as usize].locals.push((name.span, ty));
        }
    }

    pub(super) fn function_body(&mut self, f: &Function) {
        let id = self.start(f.name.span, f.span, None);
        self.local(id, &f.name); // implicit this in methods
        for p in &f.params {
            self.local(id, &p.name);
        }
        self.block(id, &f.body);
    }

    fn lambda(&mut self, parent: BodyId, site: Span, lambda: &Lambda) {
        let span = match &lambda.body {
            LambdaBody::Expr(e) => e.span,
            LambdaBody::Block(_, span) => *span,
        };
        let id = self.start(site, span, Some(parent));
        if let Some(captures) = self.facts.captures.get(&site) {
            for c in captures {
                let ty = self.ty(&c.ty);
                self.pool.bodies[id.1 as usize].captures.push(Capture {
                    site: c.name.span,
                    definition: c.definition,
                    mode: c.mode,
                    ty,
                });
            }
        }
        for p in &lambda.params {
            self.local(id, &p.name);
        }
        // Inherit the declaration parameters of the enclosing environment.
        // The synthetic Function copy in Facts is not a second source body.
        match &lambda.body {
            LambdaBody::Expr(e) => self.expr(id, e),
            LambdaBody::Block(stmts, _) => self.block(id, stmts),
        }
    }

    fn block(&mut self, id: BodyId, block: &Block) {
        use StmtKind::*;
        for stmt in block {
            match &stmt.kind {
                Bind {
                    name,
                    annotation,
                    init,
                    ..
                } => {
                    if let Some(t) = annotation {
                        self.syntax(t);
                    }
                    self.expr(id, init);
                    self.local(id, name);
                }
                Destructure { ty, value, fields } => {
                    self.syntax(ty);
                    self.expr(id, value);
                    for (_, name) in fields {
                        self.local(id, name);
                    }
                }
                Foreach {
                    binding,
                    source,
                    body,
                } => {
                    self.expr(id, source);
                    self.local(id, binding);
                    self.block(id, body);
                }
                If {
                    binding,
                    condition,
                    then_block,
                    else_block,
                } => {
                    self.expr(id, condition);
                    if let Some(name) = binding {
                        self.local(id, name);
                    }
                    self.block(id, then_block);
                    self.block(id, else_block);
                }
                While { condition, body } => {
                    self.expr(id, condition);
                    self.block(id, body);
                }
                Match(subject, arms) => {
                    self.expr(id, subject);
                    for arm in arms {
                        self.pattern(id, arm);
                        self.block(id, &arm.body);
                    }
                }
                Assign { target, value, .. } => {
                    self.expr(id, target);
                    self.expr(id, value);
                }
                Yield(e) | Throw(e) | Return(Some(e)) | Expr(e) => self.expr(id, e),
                Block(b) => self.block(id, b),
                Error | Break | Continue | Return(None) => {}
            }
        }
    }

    fn pattern<T>(&mut self, id: BodyId, arm: &Arm<T>) {
        for t in &arm.type_args {
            self.syntax(t);
        }
        if let Some(name) = &arm.binding {
            self.local(id, name);
        }
    }

    fn expr(&mut self, id: BodyId, e: &Expr) {
        self.expr_mode(id, e, Mode::Read);
    }

    fn expr_mode(&mut self, id: BodyId, e: &Expr, mode: Mode) {
        use ExprKind::*;
        self.operand(id, e, mode);
        match &e.kind {
            Lambda(l) => self.lambda(id, e.span, l),
            Call(callee, args) => {
                self.expr(id, callee);
                for a in args {
                    self.expr_mode(id, &a.expr, a.mode);
                }
            }
            Shared(_, args) | SharedGeneric(_, _, args) => {
                if let SharedGeneric(_, refs, _) = &e.kind {
                    for t in refs {
                        self.syntax(t);
                    }
                }
                for a in args {
                    self.expr_mode(id, &a.expr, a.mode);
                }
            }
            Generic(base, refs) => {
                self.expr(id, base);
                for t in refs {
                    self.syntax(t);
                }
            }
            Collection(_, refs, items) => {
                for t in refs {
                    self.syntax(t);
                }
                for item in items {
                    self.expr(id, item);
                }
            }
            List(items) | Interpolate(items) => {
                for item in items {
                    self.expr(id, item);
                }
            }
            Block(b) => self.block(id, b),
            Match(subject, arms) => {
                self.expr(id, subject);
                for arm in arms {
                    self.pattern(id, arm);
                    self.expr(id, &arm.body);
                }
            }
            With(base, fields) => {
                self.expr(id, base);
                for (_, value) in fields {
                    self.expr(id, value);
                }
            }
            Pair(a, b) | Binary(_, a, b) | Index(a, b) => {
                self.expr(id, a);
                self.expr(id, b);
            }
            Slice(base, start, end) => {
                self.expr(id, base);
                for bound in start.iter().chain(end) {
                    self.expr(id, bound);
                }
            }
            Spread(a)
            | Move(a)
            | Unary(_, a)
            | Try(a, _)
            | FromEnd(a)
            | Member(a, _)
            | OptionalMember(a, _) => self.expr(id, a),
            Error | Int(_) | Bool(_) | Byte(_) | Char(_) | String(_) | Null | Name(_) => {}
        }
    }

    fn operand(&mut self, id: BodyId, e: &Expr, mode: Mode) {
        let site = e.span;
        let facts = self.facts;
        let raw = facts.types.get(&site);
        let wanted = facts.expected.get(&site);
        let call = match &e.kind {
            ExprKind::Call(callee, _) => Some(self.call(site, callee)),
            _ => None,
        };
        // Many AST nodes (static qualifiers, method names, pair delimiters)
        // have no value. Don't count these as failed operands.
        if raw.is_none()
            && wanted.is_none()
            && call.is_none()
            && !facts.type_args.contains_key(&site)
        {
            return;
        }
        let actual = raw.and_then(|v| self.ty(v));
        let expected = wanted.and_then(|v| self.ty(v));
        let status =
            if facts.invalid_calls.contains(&site) || facts.invalid_conversions.contains(&site) {
                Status::Error
            } else if raw.is_none() {
                Status::Unchecked
            } else if actual.is_none() || (wanted.is_some() && expected.is_none()) {
                Status::Blocked
            } else {
                Status::Known
            };
        let substitution = facts.type_args.get(&site).and_then(|args| {
            let n = facts.owner_arity.get(&site).copied().unwrap_or(0);
            let (owner, function) = args.split_at_checked(n)?;
            Some((self.args(owner)?, self.args(function)?))
        });
        let body = &mut self.pool.bodies[id.1 as usize];
        let n = index(body.operands.len());
        body.operands.push(Operand {
            site,
            name: matches!(e.kind, ExprKind::Name(_)),
            mode,
            actual,
            expected,
            status,
        });
        if let Some(call) = call {
            body.calls.insert(n, call);
        }
        if let Some(args) = substitution {
            body.substitutions.insert(n, args);
        }
        if status == Status::Known
            && mode == Mode::Read
            && actual != expected
            && let (Some(from), Some(to)) = (raw, wanted)
            && let Some(conversion) = conversion(from, to)
        {
            body.conversions.insert(n, conversion);
        }
    }

    fn call(&mut self, site: Span, callee: &Expr) -> Call {
        let callee = match &callee.kind {
            ExprKind::Generic(base, _) => base.as_ref(),
            _ => callee,
        };
        let (name, receiver) = match &callee.kind {
            ExprKind::Name(n) => (n.span, None),
            ExprKind::Member(base, n) | ExprKind::OptionalMember(base, n) => (
                n.span,
                self.facts.types.get(&base.span).and_then(|v| self.ty(v)),
            ),
            _ => (callee.span, None),
        };
        let mut contracts = self.facts.contracts.get(&name).cloned().unwrap_or_default();
        contracts.sort_unstable();
        contracts.dedup();
        let declaration = match contracts.as_slice() {
            [] => self.facts.resolved.get(&name).copied(),
            [one] => Some(*one),
            _ => None,
        };
        Call {
            callee: name,
            declaration,
            contracts,
            receiver,
            receiver_mode: self.facts.receiver_modes.get(&site).copied(),
            throws: self.facts.throws.get(&site).and_then(|v| self.ty(v)),
            indirect: self.facts.indirect.contains(&site),
        }
    }
}

fn conversion(from: &Ty, to: &Ty) -> Option<Conversion> {
    match (from, to) {
        (Ty::Byte, Ty::Int) => Some(Conversion::NumericWidening),
        (Ty::Shared(a, false), Ty::Shared(b, true)) if a == b => Some(Conversion::NullableHandle),
        (Ty::Null, Ty::Shared(_, true)) => Some(Conversion::NullableHandle),
        (Ty::Function(a), Ty::Function(b)) if b.accepts(a) => Some(Conversion::BorrowFunction),
        _ => None,
    }
}
