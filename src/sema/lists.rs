//! The collection primitives share their signatures, bounds and borrowing
//! rules with the corresponding bracket forms. A Count is not a capacity.
use super::*;

fn element(ty: &Ty) -> Option<&Ty> {
    match ty {
        Ty::List(t) | Ty::ListBuilder(t) | Ty::ListView(t) => Some(t),
        _ => None,
    }
}

impl Value {
    pub(super) fn collection_count(&self) -> Option<i32> {
        match self.constant {
            Some(Constant::Count(n)) => Some(n),
            _ => None,
        }
    }
}

// Postpone only literals that require context and cannot mutate or borrow
// an operand. In particular, a key/value pair can contain a call on one
// side even if the other side has no type of its own.
fn untyped_literal(expr: &Expr) -> bool {
    match &expr.kind {
        ExprKind::Name(n) => n.text == "None",
        ExprKind::List(items) => items.iter().all(untyped_literal),
        ExprKind::Collection(_, refs, items) => {
            refs.is_empty() && items.iter().all(untyped_literal)
        }
        ExprKind::Pair(k, v) => untyped_literal(k) && untyped_literal(v),
        ExprKind::Spread(value) => untyped_literal(value),
        ExprKind::Call(callee, args) if matches!(&callee.kind, ExprKind::Name(n) if n.text == "Some") =>
        {
            matches!(args.as_slice(), [arg] if arg.mode == Mode::Read && untyped_literal(&arg.expr))
        }
        _ => false,
    }
}

// A block or nested collection can need a target while also moving a value.
// Probe in isolation only when such an operand needs a peer. The ordinary
// check below remains strictly left-to-right, including failed expressions.
fn may_need_hint(expr: &Expr) -> bool {
    match &expr.kind {
        ExprKind::Block(_) | ExprKind::Match(..) => true,
        ExprKind::List(items) | ExprKind::Collection(_, _, items) => items
            .iter()
            .any(|item| generic::needs_context(item) || may_need_hint(item)),
        ExprKind::Spread(source) => generic::needs_context(source) || may_need_hint(source),
        ExprKind::Pair(k, v) => {
            generic::needs_context(expr) || may_need_hint(k) || may_need_hint(v)
        }
        ExprKind::Call(callee, args) if matches!(&callee.kind, ExprKind::Name(n) if n.text == "Some") => {
            args.iter().any(|arg| may_need_hint(&arg.expr))
        }
        _ => false,
    }
}

// A list element, a set member, and each side of a dictionary entry use
// the same assignment rules. A fixed target never widens during inference.
pub(super) struct Element<'a> {
    target: Option<&'a Ty>,
    inferred: Option<Ty>,
    deferred: Vec<&'a Expr>,
    uses: Vec<Span>,
    hint: Option<Ty>,
}

impl<'a> Element<'a> {
    pub(super) fn new(target: Option<&'a Ty>) -> Self {
        Self {
            target,
            inferred: target.cloned(),
            deferred: vec![],
            uses: vec![],
            hint: None,
        }
    }

    pub(super) fn item(&mut self, checker: &mut Checker, expr: &'a Expr) -> Option<Value> {
        self.uses.push(expr.span);
        if self.target.is_none() && untyped_literal(expr) {
            self.deferred.push(expr);
            return None;
        }
        let target = self.target.or_else(|| {
            let hint = self.hint.as_ref()?;
            (may_need_hint(expr) && checker.argument_type(expr) == Ty::Error).then_some(hint)
        });
        let value = checker.expr_expected(expr, target);
        if checker
            .symbols
            .constraint(&value.ty, expr.span, checker.errors)
        {
            self.merge(checker, expr.span, &value.ty);
        }
        Some(value)
    }

    pub(super) fn merge(&mut self, checker: &mut Checker, at: Span, ty: &Ty) {
        match &self.inferred {
            None => self.inferred = Some(ty.clone()),
            Some(Ty::Byte) if self.target.is_none() && ty == &Ty::Int => {
                self.inferred = Some(Ty::Int)
            }
            Some(t) if t != ty => checker.expect(at, t, &Value::new(ty.clone())),
            _ => {}
        }
    }

    pub(super) fn finish(self, checker: &mut Checker) -> Option<Ty> {
        if let Some(ty) = &self.inferred {
            for site in self.uses {
                // Earlier bytes may need promotion only after seeing an int.
                // A spread's *container* never receives an element target.
                checker.facts.expected.insert(site, ty.clone());
            }
        }
        for expr in self.deferred {
            let value = checker.expr_expected(expr, self.inferred.as_ref());
            if let Some(ty) = &self.inferred {
                checker.expect(expr.span, ty, &value);
            }
        }
        self.inferred
    }

    pub(super) fn hint_from(&mut self, checker: &mut Checker, items: &[Expr], column: usize) {
        if self.target.is_some() || items.len() < 2 || !items.iter().any(may_need_hint) {
            return;
        }
        for item in items {
            let ty = match &item.kind {
                ExprKind::Pair(k, v) => checker.argument_type(if column == 0 { k } else { v }),
                ExprKind::Spread(source) => {
                    let ty = checker.argument_type(source);
                    match &ty {
                        Ty::List(t) | Ty::ListView(t) => (**t).clone(),
                        _ if let Some((key, value, false)) = ty.table() => {
                            if column == 0 {
                                key.clone()
                            } else {
                                value.cloned().unwrap_or(Ty::Error)
                            }
                        }
                        _ => continue,
                    }
                }
                _ => checker.argument_type(item),
            };
            if !matches!(ty, Ty::Error | Ty::Void | Ty::Null) {
                self.hint = Some(ty);
                break;
            }
        }
    }
}

impl Checker<'_, '_> {
    pub(super) fn spread_source(
        &mut self,
        span: Span,
        source: &Expr,
        expected: Option<&Ty>,
    ) -> Value {
        let value = self.expr_expected(source, expected);
        self.facts.types.insert(span, value.ty.clone());
        value
    }

    pub(super) fn list_literal(
        &mut self,
        span: Span,
        items: &[Expr],
        expected: Option<&Ty>,
    ) -> Value {
        let target = match expected {
            Some(Ty::List(t)) => Some(t.as_ref()),
            _ => None,
        };
        if items.is_empty() && target.is_none() {
            self.errors.push(
                Diagnostic::new("E1301", span, "空列表 [] 需要已知的列表元素类型")
                    .suggest("explicit_type", "用 List<T>() 明确空列表的元素类型"),
            );
            return Value::new(Ty::Error);
        }
        let mut element = Element::new(target);
        element.hint_from(self, items, 0);
        let mut count = Some(0i32);
        let mut empty_spreads = vec![];
        for item in items {
            if let ExprKind::Spread(source) = &item.kind {
                if target.is_none() && matches!(&source.kind, ExprKind::List(xs) if xs.is_empty()) {
                    empty_spreads.push((item.span, source));
                    continue;
                }
                let list_hint = element.hint.as_ref().and_then(|ty| {
                    (may_need_hint(item) && self.argument_type(source) == Ty::Error)
                        .then(|| Ty::List(Box::new(ty.clone())))
                });
                let value = self.spread_source(item.span, source, expected.or(list_hint.as_ref()));
                match &value.ty {
                    Ty::List(t) | Ty::ListView(t) => element.merge(self, source.span, t),
                    Ty::Error => {}
                    ty => self.error(
                        "E1601",
                        source.span,
                        format!("列表只能展开 List 或 ListView，实际为 {ty}"),
                    ),
                }
                count = count.and_then(|n| n.checked_add(value.collection_count()?));
            } else {
                element.item(self, item);
                count = count.and_then(|n| n.checked_add(1));
            }
        }
        let list = element.finish(self).map(|t| Ty::List(Box::new(t)));
        for (site, source) in empty_spreads {
            self.spread_source(site, source, list.as_ref());
        }
        Value {
            constant: count.map(Constant::Count),
            ..Value::new(list.unwrap_or(Ty::Error))
        }
    }

    pub(super) fn list_static(
        &mut self,
        span: Span,
        ty: &Ty,
        method: Option<&Name>,
        args: &[Arg],
    ) -> Value {
        match (ty, method) {
            (Ty::List(_) | Ty::ListBuilder(_), None) => {
                self.arity(span, 0, args.len());
                return Value {
                    constant: Some(Constant::Count(0)),
                    ..Value::new(ty.clone())
                };
            }
            (Ty::List(t), Some(m)) if m.text == "From" => {
                self.arity(span, 1, args.len());
                let mut list = Value::new(ty.clone());
                if let Some(arg) = args.first() {
                    let builder = self.argument(arg, Mode::Move, &Ty::ListBuilder(t.clone()));
                    list.constant = builder.collection_count().map(Constant::Count);
                }
                return list;
            }
            (Ty::Error, _) => {}
            (_, Some(m)) => {
                self.error("E1301", m.span, format!("{ty} 没有静态方法 {}", m.text));
            }
            (_, None) => self.error(
                "E1301",
                span,
                format!("不能直接构造 {ty}，请从稳定的列表借用区间"),
            ),
        }
        Value::new(Ty::Error)
    }

    pub(super) fn list_field(&mut self, receiver: &Value, field: &Name) -> Value {
        let constant = match field.text.as_str() {
            "Count" => receiver.collection_count().map(Constant::Int),
            "Capacity" if matches!(receiver.ty, Ty::ListBuilder(_)) => None,
            _ => {
                self.error(
                    "E1301",
                    field.span,
                    format!("{} 没有字段 {}", receiver.ty, field.text),
                );
                return Value::new(Ty::Error);
            }
        };
        Value {
            readonly: Some(field.span),
            shared_path: receiver.shared_path,
            constant,
            ..Value::new(Ty::Int)
        }
    }

    pub(super) fn list_method(
        &mut self,
        span: Span,
        base: &Expr,
        receiver: &Value,
        method: &Name,
        args: &[Arg],
    ) -> Value {
        let Some(t) = element(&receiver.ty) else {
            return Value::new(Ty::Error);
        };
        let name = method.text.as_str();
        let (ty, write, params): (_, _, &[&Ty]) = match (&receiver.ty, name) {
            (_, "Get") => (t.clone(), false, &[&Ty::Int]),
            (_, "TryGet") => (Ty::Option(Box::new(t.clone())), false, &[&Ty::Int]),
            (_, "IsValidIndex") => (Ty::Bool, false, &[&Ty::Int]),
            (_, "IsValidRange") => (Ty::Bool, false, &[&Ty::Int, &Ty::Int]),
            (Ty::List(_) | Ty::ListView(_), "View") => (
                Ty::ListView(Box::new(t.clone())),
                false,
                &[&Ty::Int, &Ty::Int],
            ),
            (Ty::List(_), "Slice") => (receiver.ty.clone(), false, &[&Ty::Int, &Ty::Int]),
            (Ty::ListView(_), "ToOwned") | (Ty::ListBuilder(_), "ToList") => {
                (Ty::List(Box::new(t.clone())), false, &[])
            }
            (Ty::ListBuilder(_), "Add") => (Ty::Void, true, &[t]),
            (Ty::ListBuilder(_), "Set") => (Ty::Void, true, &[&Ty::Int, t]),
            (Ty::ListBuilder(_), "RemoveLast") => (t.clone(), true, &[]),
            (Ty::ListBuilder(_), "Clear") => (Ty::Void, true, &[]),
            (Ty::ListBuilder(_), "Reserve") => (Ty::Void, true, &[&Ty::Int]),
            (Ty::ListBuilder(_), "View") => {
                self.list_origin(base, receiver, span);
                return Value::new(Ty::Error);
            }
            _ => {
                self.error(
                    "E1301",
                    method.span,
                    format!("{} 没有方法 {name}", receiver.ty),
                );
                return Value::new(Ty::Error);
            }
        };
        // call() keeps the receiver loan through all arguments and restores
        // the previous loans even for nested calls.
        if write {
            self.writable(base, receiver, false);
        }
        self.borrow_receiver(base, write, span);
        self.arity(span, params.len(), args.len());
        let mut indices = [None; 2];
        for (i, (arg, param)) in args.iter().zip(params).enumerate() {
            let v = self.argument(arg, Mode::Read, param);
            if matches!(v.ty, Ty::Int | Ty::Byte) {
                indices[i] = v.int();
            }
        }
        let mut result = Value::new(ty);
        if args.len() != params.len() {
            return result;
        }
        let count = receiver.collection_count();
        if write {
            let next = match name {
                "Add" => count.and_then(|n| n.checked_add(1)),
                "RemoveLast" => count.filter(|n| *n > 0).map(|n| n - 1),
                "Clear" => Some(0),
                _ => count, // Set and Reserve preserve the initialized prefix.
            };
            self.record_count(base, next);
        }
        let bound = |i: usize| Bound::absolute(args[i].expr.span, indices[i]);
        match name {
            "Get" | "Set" => self.check_index(bound(0), count),
            "TryGet" => result.constant = bound(0).valid_index(count).map(Constant::Present),
            "IsValidIndex" => result.constant = bound(0).valid_index(count).map(Constant::Bool),
            "IsValidRange" => {
                result.constant = valid_range(indices[0], indices[1], count).map(Constant::Bool);
            }
            "View" | "Slice" => {
                if name == "View" {
                    result.origin = self.list_origin(base, receiver, span);
                }
                result.constant = self.range_count(bound(0), bound(1), count);
            }
            "ToOwned" | "ToList" => result.constant = count.map(Constant::Count),
            "Reserve" if indices[0].is_some_and(|i| i < 0) => {
                self.error("E1302", args[0].expr.span, "Reserve 的容量不能为负数");
            }
            "RemoveLast" if count == Some(0) => {
                self.error("E1302", method.span, "空构建器不能执行 RemoveLast()");
            }
            _ => {}
        }
        result
    }

    fn list_origin(&mut self, base: &Expr, receiver: &Value, borrow: Span) -> Option<ViewOrigin> {
        if matches!(receiver.ty, Ty::ListView(_)) {
            return receiver.origin;
        }
        let builder = matches!(receiver.ty, Ty::ListBuilder(_));
        let mut d = Diagnostic::new(
            "E0901",
            base.span,
            "只能从 let 列表、只读列表形参或有效的 ListView 借用区间",
        );
        if let ExprKind::Name(n) = &base.kind
            && let Some(id) = self.index(n)
        {
            let local = &self.locals[id];
            if !builder && !local.rebind && local.value.readonly.is_some() {
                return Some(ViewOrigin {
                    required: id + 1,
                    source: local.name.span,
                    borrow,
                });
            }
            d = d.related(local.name.span, "unstable_source");
        }
        self.errors.push(if builder {
            d.suggest(
                "bind_snapshot",
                "用 ToList() 复制全部元素并绑定到 let，再借用快照",
            )
        } else {
            d.suggest("bind_snapshot", "先用 let 保存列表，可能增加一次引用计数")
        });
        None
    }

    fn indexed_element(&mut self, base: &Expr, receiver: &Value, prefix_end: usize) -> Option<Ty> {
        match &receiver.ty {
            Ty::String | Ty::View => {
                // Include trivia before the operand when the parser did not
                // retain the exact '[' position. Never split a UTF-8 scalar.
                let bracket = Span::at(base.span.file, base.span.end, prefix_end);
                self.errors.push(
                    Diagnostic::new("E0008", bracket, "字符串的 UTF-8 字节与 Unicode 标量并不一一对应，不能使用下标或区间")
                        .suggest("byte_length", "用 ByteLength 获取 UTF-8 字节数，ByteAt(i) 读取字节")
                        .suggest("rune_count", "用 string.RuneCount() 扫描并统计 Unicode 标量，CharAtByte(i) 从字节偏移解码"),
                );
                None
            }
            Ty::Error => None,
            ty => {
                let t = element(ty);
                if t.is_none() {
                    self.error("E1301", base.span, format!("{ty} 不支持下标或区间"));
                }
                t.cloned()
            }
        }
    }

    pub(super) fn list_index(&mut self, span: Span, base: &Expr, index: &Expr) -> Value {
        self.subscript(span, base, index, None)
    }

    pub(super) fn list_assign(&mut self, target: &Expr, op: AssignOp, value: &Expr) {
        if let ExprKind::Index(base, index) = &target.kind {
            let dest = self.subscript(target.span, base, index, Some((op, value)));
            self.facts.types.insert(target.span, dest.ty);
        } else {
            let dest = self.expr(target);
            if dest.ty != Ty::Error {
                self.error("E1301", target.span, "不能给列表区间赋值");
            }
            self.expr(value);
        }
    }

    fn subscript(
        &mut self,
        span: Span,
        base: &Expr,
        index: &Expr,
        assignment: Option<(AssignOp, &Expr)>,
    ) -> Value {
        let receiver = self.expr(base);
        if receiver.ty.table().is_some() {
            return self.table_subscript(span, base, &receiver, index, assignment);
        }
        let Some(t) = self.indexed_element(base, &receiver, index.span.start) else {
            if let Some((_, value)) = assignment {
                self.expr(value);
            }
            return Value::new(Ty::Error);
        };
        let mark = self.loans.len();
        let write = assignment.is_some() && matches!(receiver.ty, Ty::ListBuilder(_));
        if let Some((op, _)) = assignment {
            if !write {
                self.error(
                    "E1301",
                    span,
                    "只有 ListBuilder 支持下标赋值，列表和视图的元素只读",
                );
            } else if op != AssignOp::Set {
                self.error("E1301", span, "下标不支持复合赋值，请先取值再用 = 写入");
            } else {
                self.writable(base, &receiver, false);
            }
        }
        self.borrow(base, write);
        let i = self.list_bound(index);
        self.check_index(i, receiver.collection_count());
        if let Some((_, expr)) = assignment {
            let v = self.expr_expected(expr, Some(&t));
            self.expect(expr.span, &t, &v);
            if write {
                self.record_count(base, receiver.collection_count());
            }
        }
        self.end_loans(mark, span);
        self.loans.truncate(mark);
        Value::new(t)
    }

    pub(super) fn list_slice(
        &mut self,
        span: Span,
        base: &Expr,
        start: Option<&Expr>,
        end: Option<&Expr>,
    ) -> Value {
        let receiver = self.expr(base);
        let prefix_end = match (start, end) {
            (Some(e), _) => e.span.start,
            (None, Some(e)) if e.span.start == base.span.end + "[..".len() => base.span.end + 1,
            (None, None) if span.end == base.span.end + "[..]".len() => base.span.end + 1,
            _ => span.end,
        };
        let Some(t) = self.indexed_element(base, &receiver, prefix_end) else {
            return Value::new(Ty::Error);
        };
        let origin = self.list_origin(base, &receiver, span);
        let mark = self.loans.len();
        self.borrow(base, false);
        let a = start.map_or(Bound::absolute(span, Some(0)), |e| self.list_bound(e));
        let b = end.map_or(
            Bound {
                span,
                offset: Some(0),
                from_end: true,
            },
            |e| self.list_bound(e),
        );
        self.end_loans(mark, span);
        self.loans.truncate(mark);
        let constant = self.range_count(a, b, receiver.collection_count());
        Value {
            origin,
            constant,
            ..Value::new(Ty::ListView(Box::new(t)))
        }
    }

    fn list_bound(&mut self, expr: &Expr) -> Bound {
        let (arg, from_end) = match &expr.kind {
            ExprKind::FromEnd(e) => {
                self.facts.types.insert(expr.span, Ty::Int);
                (e.as_ref(), true)
            }
            _ => (expr, false),
        };
        let value = self.expr(arg);
        self.expect(arg.span, &Ty::Int, &value);
        let offset = match value.ty {
            Ty::Int | Ty::Byte => value.int(),
            _ => None,
        };
        Bound {
            span: expr.span,
            offset,
            from_end,
        }
    }

    // A write loan invalidates the slot. Only the built-in operations
    // know the count after the call, and only a whole local owns a slot.
    pub(super) fn record_count(&mut self, base: &Expr, count: Option<i32>) {
        if let ExprKind::Name(name) = &base.kind
            && let Some(id) = self.index(name)
        {
            self.flow
                .set_count(self.locals[id].slot, count.map(Constant::Count));
        }
    }

    fn check_index(&mut self, index: Bound, count: Option<i32>) {
        if index.valid_index(count) == Some(false) {
            let limit = count.map_or("Count".to_owned(), |n| n.to_string());
            let range = if index.from_end {
                format!("倒数下标 ^n 需要 1 ≤ n ≤ {limit}")
            } else {
                format!("下标 i 需要 0 ≤ i < {limit}")
            };
            self.error(
                "E1302",
                index.span,
                format!("{} 越界，{range}", index.label()),
            );
        }
    }

    // A successful range of fixed width has a known Count, even on an
    // unknown-length parameter. Compare two relative offsets in reverse.
    fn range_count(&mut self, start: Bound, end: Bound, count: Option<i32>) -> Option<Constant> {
        for bound in [start, end] {
            if let Some(i) = bound.offset
                && (i < 0 || count.is_some_and(|n| i > n))
            {
                let limit = count.map_or("Count".to_owned(), |n| n.to_string());
                self.error(
                    "E1302",
                    bound.span,
                    format!(
                        "区间端点 {} 越界，偏移量必须在 0 到 {limit} 之间",
                        bound.label()
                    ),
                );
                return None;
            }
        }
        let (a, b) = (start.offset?, end.offset?);
        let width = match (start.from_end, end.from_end) {
            (false, false) => b - a,
            (true, true) => a - b,
            (false, true) => count? - b - a,
            (true, false) => b - (count? - a),
        };
        if width < 0 {
            let at = Span::at(start.span.file, start.span.start, end.span.end);
            self.error(
                "E1302",
                at,
                format!("区间起点 {} 不能大于终点 {}", start.label(), end.label()),
            );
            return None;
        }
        Some(Constant::Count(width))
    }
}

#[derive(Clone, Copy)]
struct Bound {
    span: Span,
    offset: Option<i32>,
    from_end: bool,
}

impl Bound {
    fn absolute(span: Span, offset: Option<i32>) -> Self {
        Self {
            span,
            offset,
            from_end: false,
        }
    }

    fn label(self) -> String {
        match (self.from_end, self.offset) {
            (true, Some(n)) => format!("^{n}"),
            (false, Some(i)) => i.to_string(),
            (_, None) => "下标".into(),
        }
    }

    fn valid_index(self, count: Option<i32>) -> Option<bool> {
        if count == Some(0) {
            return Some(false);
        }
        let i = self.offset?;
        if self.from_end {
            if i <= 0 {
                return Some(false);
            }
            return Some(i <= count?);
        }
        if !(0..i32::MAX).contains(&i) {
            return Some(false);
        }
        Some(i < count?)
    }
}

fn valid_range(start: Option<i32>, end: Option<i32>, count: Option<i32>) -> Option<bool> {
    if [start, end]
        .into_iter()
        .flatten()
        .any(|i| i < 0 || count.is_some_and(|n| i > n))
        || start.zip(end).is_some_and(|(a, b)| a > b)
    {
        return Some(false);
    }
    Some(start? <= end? && end? <= count?)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn main(body: &str) -> String {
        format!("int Main() {{ {body} return 0; }}")
    }

    #[track_caller]
    fn reject(source: &str, code: &str) -> Diagnostic {
        let errors = crate::check(source, true).unwrap_err();
        errors
            .iter()
            .find(|e| e.code == code)
            .unwrap_or_else(|| panic!("{source}: expected {code}, got {errors:?}"))
            .clone()
    }

    #[test]
    fn expected_elements_and_promotions_preserve_operand_types() {
        let source = "List<List<int>> Make() { return [[], [b'x']]; }
            int Main() {
                let mixed = [b'A', 2, b'B'];
                let nested = [[], [1]];
                let options = [None, Some(2), None];
                var b = ListBuilder<List<int>>();
                b.Add([]);
                b[^1] = [b'C'];
                let v = mixed[1..^0];
                return v.TryGet(0) ?? b[0][0];
            }";
        let facts = crate::check(source, true).unwrap().facts;
        let list = Ty::List(Box::new(Ty::Int));
        for (site, expected) in [
            ("[b'A', 2, b'B']", list.clone()),
            ("[[], [1]]", Ty::List(Box::new(list.clone()))),
            (
                "[None, Some(2), None]",
                Ty::List(Box::new(Ty::Option(Box::new(Ty::Int)))),
            ),
            ("[]", list.clone()),
            ("[b'C']", list.clone()),
            ("b'C'", Ty::Byte),
            ("b[^1]", list),
            ("^1", Ty::Int),
            ("^0", Ty::Int),
            ("mixed[1..^0]", Ty::ListView(Box::new(Ty::Int))),
            ("v.TryGet(0)", Ty::Option(Box::new(Ty::Int))),
        ] {
            let at = source.find(site).unwrap();
            assert_eq!(
                facts.types[&Span::new(at, at + site.len())],
                expected,
                "{site}"
            );
        }
        let d = reject(&main("let a = [1, false];"), "E0104");
        assert_eq!(d.expected_type.as_deref(), Some("int"));
        assert_eq!(d.actual_type.as_deref(), Some("bool"));
        reject(&main("let a = [StringBuilder()];"), "E1001");
        reject(&main("let a = [1]; let views = [a[..]];"), "E1001");
    }

    #[test]
    fn spread_copies_only_the_view_and_preserves_source_facts() {
        let src = "List<int> More() { return [1, 2]; }
            List<int> Copy() {
                let bytes = [b'x', b'y', b'z'];
                let tail = bytes[1..];
                let copy = [..[], ..tail, 3, ..bytes];
                let last = copy[5];
                return [..copy, ..More(), bytes[0]];
            }
            int Main() { return Copy().Count; }";
        let facts = crate::check(src, true).unwrap().facts;
        let list = Ty::List(Box::new(Ty::Int));
        let view = Ty::ListView(Box::new(Ty::Byte));
        for (site, expected) in [
            ("[..[], ..tail, 3, ..bytes]", list.clone()),
            ("..[]", list.clone()),
            ("..tail", view.clone()),
            ("bytes[1..]", view),
            ("..bytes", Ty::List(Box::new(Ty::Byte))),
            ("..More()", list),
        ] {
            let at = src.find(site).unwrap();
            assert_eq!(facts.types[&Span::new(at, at + site.len())], expected);
        }
        assert_eq!(facts.calls["Copy"].len(), 1);
        let bad = src.replace("copy[5]", "copy[6]");
        let d = reject(&bad, "E1302");
        assert_eq!(&bad[d.primary.start..d.primary.end], "6");
        // A dynamic spread cannot turn the number of syntax items into a bound.
        crate::check(&src.replace("Copy().Count", "[..More()][2]"), true).unwrap();
        reject(&main("var b = ListBuilder<int>(); let x = [..b];"), "E1601");
        reject(&main("let x = [1, ..[true]];"), "E0104");
        reject(&main("let x = [..[]];"), "E1301");
    }

    #[test]
    fn getters_produce_values_before_receiver_activation() {
        let source = main(
            "var b = ListBuilder<int>(); b.Add(41); b.Add(b.Count);
            b.Add(b[0]); b.Set(0, b.Get(1)); b.Reserve(b.Capacity);",
        );
        let facts = crate::check(&source, true).unwrap().facts;
        for call in [
            "b.Add(b.Count)",
            "b.Add(b[0])",
            "b.Set(0, b.Get(1))",
            "b.Reserve(b.Capacity)",
        ] {
            let start = source.find(call).unwrap();
            let site = Span::new(start, start + call.len());
            assert_eq!(facts.receiver_modes[&site], Mode::Mut);
            let phases = facts
                .accesses
                .iter()
                .filter(|a| a.site.start == start && a.related == Some(site))
                .map(|a| a.action)
                .collect::<Vec<_>>();
            assert_eq!(phases, ["reserve", "activate", "release"]);
        }
        let d = reject(&main("var b = ListBuilder<int>(); b.Add(b[0]);"), "E1302");
        assert!(d.message.contains("越界"));
    }

    #[test]
    fn context_for_nested_results_does_not_replay_moves_or_convert_stored_lists() {
        for items in [
            "{ Take(move b); yield []; }, [42]",
            "[42], { Take(move b); yield []; }",
            "..[[]], { Take(move b); yield [42]; }",
        ] {
            let source = format!("void Take(move ListBuilder<int> x) {{}}
                int Main() {{ var b = ListBuilder<int>(); let values = [{items}]; return values.Count; }}");
            let facts = crate::check(&source, true).unwrap().facts;
            assert_eq!(facts.calls["Main"].len(), 1);
            assert_eq!(
                facts.accesses.iter().filter(|a| a.action == "move").count(),
                1
            );
            let start = source.find("[]").unwrap();
            assert_eq!(
                facts.types[&Span::new(start, start + 2)],
                Ty::List(Box::new(Ty::Int))
            );
        }
        reject(
            &main("let bytes = [b'*']; let xs = [bytes, [42]];"),
            "E0104",
        );
        let source = main("let values = [b'*', 42];");
        let facts = crate::check(&source, true).unwrap().facts;
        let start = source.find("b'*'").unwrap();
        let site = Span::new(start, start + 4);
        assert_eq!(facts.types[&site], Ty::Byte);
        assert_eq!(facts.expected[&site], Ty::Int);
    }

    #[test]
    fn dictionary_columns_complete_block_elements_independently() {
        for items in [
            "{ yield None; }: [42], Some(1): { yield []; }",
            "Some(1): { yield []; }, { yield None; }: [42]",
        ] {
            let source = main(&format!("let values = Dictionary {{ {items} }};"));
            let facts = crate::check(&source, true).unwrap().facts;
            let at = source.find("values").unwrap();
            assert_eq!(
                facts.locals[&Span::new(at, at + 6)],
                Ty::applied(
                    "Dictionary",
                    vec![Ty::Option(Box::new(Ty::Int)), Ty::List(Box::new(Ty::Int))]
                )
            );
        }
    }

    #[test]
    fn collection_signatures_and_loans() {
        for (body, code) in [
            ("let a = ListView<int>();", "E1301"),
            ("let a = [1]; let n = a.Capacity;", "E1301"),
            ("let a = [1]; let v = a[..]; v.Slice(0,1);", "E1301"),
            ("let a = [1]; a.Get();", "E0109"),
            ("let a = [1]; a.Get(false);", "E0104"),
            ("let b = ListBuilder<int>(); b.Add(1);", "E0202"),
            (
                "var b = ListBuilder<int>(); b.Add(1); b.Add(b.RemoveLast());",
                "E0204",
            ),
            (
                "var b = ListBuilder<int>(); b.Add(0); b[0] = b[0];",
                "E0204",
            ),
            (
                "var b = ListBuilder<int>(); let l = List<int>.From(b);",
                "E0206",
            ),
            (
                "var b = ListBuilder<int>(); let l = List<bool>.From(move b);",
                "E0104",
            ),
        ] {
            reject(&main(body), code);
        }
        let source = main("var a = [1]; let v = a.View(0,1);");
        let d = reject(&source, "E0901");
        assert!(
            d.related
                .iter()
                .any(|(s, _)| s.start == source.find("a =").unwrap())
        );
        for subscript in ["s[0]", "s[..]", "s[..1]", "s[0..]"] {
            let source = main(&format!(
                "let t = \"中\"; let s = t.ViewBytes(0,3); {subscript};"
            ));
            let d = reject(&source, "E0008");
            assert_eq!(&source[d.primary.start..d.primary.end], "[");
        }
    }

    #[test]
    fn bounds_follow_fixed_width_subviews_and_copies() {
        for expr in [
            "a[^0]",
            "a[^-1]",
            "a[^1..^2]",
            "a[..-1]",
            "a[1..3][2]",
            "a[^2..].Get(2)",
            "a.View(1,2).ToOwned()[1]",
            "a.Slice(1,1)[0]",
            "a[2147483647]",
            "a[-2147483648]",
        ] {
            let source =
                format!("void F(List<int> a) {{ let x = {expr}; }} int Main() {{ return 0; }}");
            reject(&source, "E1302");
        }
        crate::check(
            &main(
                "let a = [1]; let v = a[^0..];
            v.TryGet(-1); v.IsValidIndex(0); v.IsValidRange(2, 1);
            let s = a.Slice(1,1); let y = a[^1..1].Get(0);",
            ),
            true,
        )
        .unwrap();
    }

    #[test]
    fn reserve_never_initializes_slots_and_mutation_may_change_count() {
        for stmt in [
            "b.RemoveLast();",
            "b.Reserve(4); b[0] = 1;",
            "b.Reserve(1); b.Set(0, 1);",
            "b.Add(1); b.Clear(); b.RemoveLast();",
            "b.Add(1); b.RemoveLast(); b.Get(0);",
            "b.Add(1); b[0] = 2; b.Set(0, 3); b[1];",
            "b.Add(1); b = ListBuilder<int>(); b.RemoveLast();",
            "b.Add(1); let saved = List<int>.From(move b); saved[1];",
            "b.Add(1); let saved = b.ToList(); saved[1];",
        ] {
            reject(
                &main(&format!("var b = ListBuilder<int>(); {stmt}")),
                "E1302",
            );
        }
        crate::check(
            "void Add(mut ListBuilder<int> b) { b.Add(1); }
            int Main() {
                var b = ListBuilder<int>();
                Add(mut b);
                b.RemoveLast();
                if (true) { b.Add(2); }
                return b[0];
            }",
            true,
        )
        .unwrap();
    }
}
