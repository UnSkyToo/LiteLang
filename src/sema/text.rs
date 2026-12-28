//! StringView is a non-owning value. Its origin follows aliases and value
//! joins, independently of any constant UTF-8 contents known to the checker.
use super::*;

// Never expand repeated doubling of a constant string without bound.
// Larger computed texts retain their exact length for range checks.
pub(super) const FOLD_LIMIT: usize = 1024 * 1024;

impl Value {
    pub(super) fn byte_length(&self) -> Option<i32> {
        match &self.constant {
            Some(Constant::Text(s)) => i32::try_from(s.len()).ok(),
            Some(Constant::ByteLength(n)) => Some(*n),
            _ => None,
        }
    }

    pub(super) fn int(&self) -> Option<i32> {
        if let Some(Constant::Int(i)) = self.constant {
            Some(i)
        } else {
            None
        }
    }

    pub(super) fn text(&self) -> Option<&str> {
        if let Some(Constant::Text(s)) = &self.constant {
            Some(s)
        } else {
            None
        }
    }
}

impl Checker<'_, '_> {
    fn view_origin(&mut self, base: &Expr, borrow: Span) -> Option<ViewOrigin> {
        let mut unstable = None;
        match &base.kind {
            ExprKind::String(_) => {
                return Some(ViewOrigin {
                    required: 0,
                    source: base.span,
                    borrow,
                });
            }
            ExprKind::Name(n) if let Some(id) = self.index(n) => {
                let local = &self.locals[id];
                if !local.rebind && local.value.readonly.is_some() {
                    return Some(ViewOrigin {
                        required: id + 1,
                        source: local.name.span,
                        borrow,
                    });
                }
                unstable = Some(local.name.span);
            }
            _ => {}
        }
        let mut d = Diagnostic::new(
            "E0901",
            base.span,
            "ViewBytes 只能借用字符串字面量、let 字符串或只读字符串形参",
        )
        .suggest(
            "bind_snapshot",
            "先用 let 保存稳定的字符串快照，可能增加一次引用计数",
        );
        if let Some(at) = unstable {
            d = d.related(at, "unstable_source");
        }
        self.errors.push(d);
        None
    }

    pub(super) fn view_escape(&mut self, at: Span, v: &Value) {
        let mut d = if matches!(v.ty, Ty::ListView(_)) {
            Diagnostic::new("E0902", at, "ListView 不能离开来源的有效范围或从函数返回")
                .suggest("to_owned", "用 ToOwned() 复制所选元素并保存为 List")
        } else {
            Diagnostic::new("E0902", at, "StringView 不能离开来源的有效范围或从函数返回")
                .suggest("return_range", "调用方仍持有原文时可传递字节区间")
                .suggest("to_owned", "用 ToOwned() 复制所选文本并保存为 string")
        };
        if let Some(origin) = v.origin {
            d = d.related(origin.borrow, "view_created");
            if origin.source != origin.borrow {
                d = d.related(origin.source, "view_source");
            }
        }
        self.errors.push(d);
    }

    pub(super) fn text_method(
        &mut self,
        span: Span,
        base: &Expr,
        receiver: &Value,
        method: &Name,
        args: &[Arg],
    ) -> Value {
        let name = method.text.as_str();
        let (ty, count) = match (&receiver.ty, name) {
            (Ty::String, "RuneCount") => (Ty::Int, 0),
            (Ty::String, "IsBoundary") => (Ty::Bool, 1),
            (Ty::String, "ViewBytes") => (Ty::View, 2),
            (Ty::String, "SliceBytes") => (Ty::String, 2),
            (Ty::View, "Equals") => (Ty::Bool, 1),
            (Ty::View, "ToOwned") => (Ty::String, 0),
            (_, "ByteAt") => (Ty::Byte, 1),
            (_, "CharAtByte") => (Ty::Char, 1),
            _ => {
                self.error(
                    "E0108",
                    method.span,
                    format!("{} 没有方法 {name}", receiver.ty),
                );
                return Value::new(Ty::Error);
            }
        };
        self.borrow_receiver(base, false, span);
        self.arity(span, count, args.len());
        let mut result = Value::new(ty);
        if result.ty == Ty::View {
            result.origin = self.view_origin(base, span);
        }
        let text = receiver.text();
        let length = receiver.byte_length();
        if name == "Equals" {
            if let Some(arg) = args.first() {
                let other = self.argument(arg, Mode::Read, &Ty::String);
                result.constant = text.zip(other.text()).map(|(a, b)| Constant::Bool(a == b));
            }
            return result;
        }
        let mut indices = [None, None];
        for (i, arg) in args.iter().take(count).enumerate() {
            indices[i] = self.argument(arg, Mode::Read, &Ty::Int).int();
        }
        if count != args.len() {
            return result;
        }
        let [start, end] = indices;
        match name {
            "RuneCount" => result.constant = text.map(|s| Constant::Int(s.chars().count() as i32)),
            "ToOwned" => result.constant = receiver.constant.clone(),
            "IsBoundary" => {
                result.constant = start
                    .zip(text)
                    .map(|(i, s)| Constant::Bool(s.is_char_boundary(i as usize)));
            }
            "ByteAt" | "CharAtByte" => {
                if let Some(i) = start {
                    let at = i as usize;
                    if i < 0
                        || length.is_some_and(|len| i >= len)
                        || (name == "CharAtByte" && text.is_some_and(|s| !s.is_char_boundary(at)))
                    {
                        self.error(
                            "E0903",
                            args[0].expr.span,
                            format!("{name} 的字节偏移 {i} 越界或不在标量起点"),
                        );
                    } else if let Some(s) = text {
                        let code = if name == "ByteAt" {
                            s.as_bytes()[at] as i32
                        } else {
                            s[at..].chars().next().unwrap() as i32
                        };
                        result.constant = Some(Constant::Int(code));
                    }
                }
            }
            "ViewBytes" | "SliceBytes" => {
                for (arg, index) in args.iter().zip(indices) {
                    if let Some(i) = index
                        && (i < 0
                            || length.is_some_and(|n| i > n)
                            || text.is_some_and(|s| !s.is_char_boundary(i as usize)))
                    {
                        self.error(
                            "E0903",
                            arg.expr.span,
                            format!("{name} 的端点 {i} 越界或不在 UTF-8 标量边界"),
                        );
                        return result;
                    }
                }
                if let (Some(a), Some(b)) = (start, end) {
                    if a > b {
                        let range =
                            Span::at(span.file, args[0].expr.span.start, args[1].expr.span.end);
                        self.error(
                            "E0903",
                            range,
                            format!("{name} 的起点 {a} 不能大于终点 {b}"),
                        );
                    } else if let Some(s) = text {
                        result.constant = Some(Constant::Text(s[a as usize..b as usize].into()));
                    } else {
                        result.constant = Some(Constant::ByteLength(b - a));
                    }
                }
            }
            _ => unreachable!(),
        }
        result
    }
}
