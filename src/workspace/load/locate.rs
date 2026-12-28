//! A parser works on one file at a time. Assign its final union FileId only
//! after discovering all imports, without parsing a second time or changing
//! byte offsets, recovery contexts or the AST's original names.
use crate::{
    ast::*,
    diag::{Diagnostic, Fix, Parsed},
};

pub(super) trait Locate {
    fn locate(&mut self, file: FileId);
}

impl Locate for Span {
    fn locate(&mut self, file: FileId) {
        self.file = file;
    }
}

impl<T: Locate> Locate for Vec<T> {
    fn locate(&mut self, file: FileId) {
        for item in self {
            item.locate(file);
        }
    }
}

impl<T: Locate> Locate for Option<T> {
    fn locate(&mut self, file: FileId) {
        if let Some(item) = self {
            item.locate(file);
        }
    }
}

impl<T: Locate> Locate for Box<T> {
    fn locate(&mut self, file: FileId) {
        (**self).locate(file);
    }
}

impl<A: Locate, B: Locate> Locate for (A, B) {
    fn locate(&mut self, file: FileId) {
        self.0.locate(file);
        self.1.locate(file);
    }
}

macro_rules! fields {
    ($ty:ty, $($field:ident),+) => {
        impl Locate for $ty {
            fn locate(&mut self, file: FileId) {
                $( self.$field.locate(file); )+
            }
        }
    }
}

fields!(Parsed, program, diagnostics);
impl Locate for Fix {
    fn locate(&mut self, file: FileId) {
        for (span, _) in &mut self.edits {
            span.locate(file);
        }
    }
}
fields!(Name, span);
fields!(TypeRef, span);
fields!(Interface, name, type_params, constraints, methods, span);
fields!(InterfaceRef, name, args, full_span);
fields!(Constraint, parameter, bounds, span);
fields!(EnumDecl, constraints, type_params, name, variants, span);
fields!(Variant, name, payload);
fields!(
    TypeDecl,
    implements,
    constraints,
    type_params,
    constructor,
    name,
    fields,
    methods,
    span
);
fields!(Field, span, name, ty);
fields!(
    Function,
    borrowed,
    constraints,
    error_params,
    type_params,
    throws,
    name,
    params,
    ret,
    body,
    span
);
fields!(Param, name, ty);
fields!(Stmt, kind, span);
fields!(Expr, kind, span);
fields!(Lambda, captures, params, body);
fields!(LambdaBinding, name, span);
impl Locate for LambdaBody {
    fn locate(&mut self, file: FileId) {
        match self {
            Self::Expr(expr) => expr.locate(file),
            Self::Block(body, span) => {
                body.locate(file);
                span.locate(file);
            }
        }
    }
}
fields!(Arm<Block>, type_args, pattern, binding, body, span);
fields!(Arm<Expr>, type_args, pattern, binding, body, span);
fields!(Arg, expr, span);

impl Locate for Program {
    fn locate(&mut self, file: FileId) {
        debug_assert!(self.modules.is_empty());
        self.imports.locate(file);
        self.aliases = std::mem::take(&mut self.aliases)
            .into_iter()
            .map(|mut pair| {
                pair.locate(file);
                pair
            })
            .collect();
        self.interfaces.locate(file);
        self.error_decls.locate(file);
        self.enums.locate(file);
        self.types.locate(file);
        self.functions.locate(file);
    }
}

impl Locate for Diagnostic {
    fn locate(&mut self, file: FileId) {
        self.primary.locate(file);
        self.skipped.locate(file);
        self.fixes.locate(file);
        if let Some((span, _)) = &mut self.inserted {
            span.locate(file);
        }
        for (span, _) in &mut self.related {
            span.locate(file);
        }
        for (_, _, span) in &mut self.paths {
            span.locate(file);
        }
        for (_, span) in self.candidates.iter_mut().chain(&mut self.gc_path) {
            span.locate(file);
        }
    }
}

impl Locate for StmtKind {
    fn locate(&mut self, file: FileId) {
        use StmtKind::*;
        match self {
            Error | Break | Continue => (),
            Foreach {
                binding,
                source,
                body,
            } => {
                binding.locate(file);
                source.locate(file);
                body.locate(file);
            }
            Destructure { ty, fields, value } => {
                ty.locate(file);
                fields.locate(file);
                value.locate(file);
            }
            Yield(e) | Throw(e) | Expr(e) => e.locate(file),
            Match(e, arms) => {
                e.locate(file);
                arms.locate(file);
            }
            Bind {
                name,
                annotation,
                init,
                ..
            } => {
                name.locate(file);
                annotation.locate(file);
                init.locate(file);
            }
            Assign { target, value, .. } => {
                target.locate(file);
                value.locate(file);
            }
            Return(value) => value.locate(file),
            If {
                binding,
                condition,
                then_block,
                else_block,
            } => {
                binding.locate(file);
                condition.locate(file);
                then_block.locate(file);
                else_block.locate(file);
            }
            While { condition, body } => {
                condition.locate(file);
                body.locate(file);
            }
            Block(body) => body.locate(file),
        }
    }
}

impl Locate for ExprKind {
    fn locate(&mut self, file: FileId) {
        use ExprKind::*;
        match self {
            Error | Byte(_) | Char(_) | Int(_) | Bool(_) | String(_) | Null => (),
            Lambda(lambda) => lambda.locate(file),
            Name(n) => n.locate(file),
            Spread(e) | Move(e) | FromEnd(e) | Unary(_, e) => e.locate(file),
            Collection(n, types, items) => {
                n.locate(file);
                types.locate(file);
                items.locate(file);
            }
            Pair(a, b) | Index(a, b) | Binary(_, a, b) => {
                a.locate(file);
                b.locate(file);
            }
            Generic(e, types) => {
                e.locate(file);
                types.locate(file);
            }
            OptionalMember(e, n) | Member(e, n) => {
                e.locate(file);
                n.locate(file);
            }
            List(items) | Interpolate(items) => items.locate(file),
            Slice(e, start, end) => {
                e.locate(file);
                start.locate(file);
                end.locate(file);
            }
            Block(body) => body.locate(file),
            Match(e, arms) => {
                e.locate(file);
                arms.locate(file);
            }
            Try(e, mapping) => {
                e.locate(file);
                mapping.locate(file);
            }
            Call(e, args) => {
                e.locate(file);
                args.locate(file);
            }
            Shared(n, args) => {
                n.locate(file);
                args.locate(file);
            }
            SharedGeneric(n, types, args) => {
                n.locate(file);
                types.locate(file);
                args.locate(file);
            }
            With(e, fields) => {
                e.locate(file);
                fields.locate(file);
            }
        }
    }
}
