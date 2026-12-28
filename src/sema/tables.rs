//! Ordered dictionary and set primitives. Keep the type of each operand
//! intact in Facts, even when its value is promoted on insertion.
use super::lists::Element;
use super::*;

impl Checker<'_, '_> {
    pub(super) fn table_static(
        &mut self,
        span: Span,
        ty: &Ty,
        method: Option<&str>,
        args: &[Arg],
    ) -> Value {
        let Some((key, value, builder)) = ty.table() else {
            return Value::new(Ty::Error);
        };
        match method {
            None => {
                self.arity(span, 0, args.len());
                Value {
                    constant: Some(Constant::Count(0)),
                    ..Value::new(ty.clone())
                }
            }
            Some("From") if !builder => {
                let source = match value {
                    Some(v) => Ty::applied("DictionaryBuilder", vec![key.clone(), v.clone()]),
                    None => Ty::applied("SetBuilder", vec![key.clone()]),
                };
                self.arity(span, 1, args.len());
                let mut result = Value::new(ty.clone());
                if let Some(arg) = args.first() {
                    result.constant = self.argument(arg, Mode::Move, &source).constant;
                }
                result
            }
            Some(name) => {
                self.error("E1601", span, format!("{ty} 没有静态方法 {name}"));
                Value::new(Ty::Error)
            }
        }
    }

    pub(super) fn table_field(&mut self, receiver: &Value, field: &Name) -> Value {
        let constant = match field.text.as_str() {
            "Count" => receiver.collection_count().map(Constant::Int),
            "Capacity" if matches!(receiver.ty.table(), Some((_, _, true))) => None,
            _ => {
                self.error(
                    "E1601",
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

    pub(super) fn table_method(
        &mut self,
        span: Span,
        base: &Expr,
        receiver: &Value,
        method: &Name,
        args: &[Arg],
    ) -> Value {
        let Some((key, value, builder)) = receiver.ty.table() else {
            return Value::new(Ty::Error);
        };
        let name = method.text.as_str();
        let optional = |v: &Ty| Ty::Option(Box::new(v.clone()));
        let inserted = |v: &Ty| Ty::applied("InsertResult", vec![v.clone()]);
        let (ty, write, params): (_, _, &[&Ty]) = match (name, value, builder) {
            ("ContainsKey", Some(_), _) | ("Contains", None, _) => (Ty::Bool, false, &[key]),
            ("Get", Some(v), _) => (v.clone(), false, &[key]),
            ("TryGet", Some(v), _) => (optional(v), false, &[key]),
            ("ContainsView", _, _) if *key == Ty::String => (Ty::Bool, false, &[&Ty::View]),
            ("TryGetView", Some(v), _) if *key == Ty::String => (optional(v), false, &[&Ty::View]),
            ("Add", Some(v), true) => (Ty::Void, true, &[key, v]),
            ("TryAdd", Some(v), true) => (Ty::Bool, true, &[key, v]),
            ("Insert", Some(v), true) => (inserted(v), true, &[key, v]),
            ("InsertView", Some(v), true) if *key == Ty::String => {
                (inserted(v), true, &[&Ty::View, v])
            }
            ("Upsert", Some(v), true) => (optional(v), true, &[key, v]),
            ("Remove", Some(v), true) => (optional(v), true, &[key]),
            ("Add" | "Remove", None, true) => (Ty::Bool, true, &[key]),
            ("ToDictionary", Some(v), true) => (
                Ty::applied("Dictionary", vec![key.clone(), v.clone()]),
                false,
                &[],
            ),
            ("ToSet", None, true) => (Ty::applied("Set", vec![key.clone()]), false, &[]),
            ("Reserve", _, true) => (Ty::Void, true, &[&Ty::Int]),
            ("Clear", _, true) => (Ty::Void, true, &[]),
            _ => {
                self.error(
                    "E1601",
                    method.span,
                    format!("{} 没有方法 {name}", receiver.ty),
                );
                return Value::new(Ty::Error);
            }
        };
        if write {
            self.writable(base, receiver, false);
        }
        // call_expected restores the enclosing loans after the last argument.
        self.borrow_receiver(base, write, span);
        self.arity(span, params.len(), args.len());
        for (arg, param) in args.iter().zip(params) {
            let actual = self.argument(arg, Mode::Read, param);
            if name == "Reserve" && actual.ty == Ty::Int && actual.int().is_some_and(|n| n < 0) {
                self.error("E1601", arg.expr.span, "Reserve 的容量不能为负数");
            }
        }
        if write && args.len() == params.len() {
            // The write loan invalidated the old count. Only restore a fact
            // true on every successful return, including hits and misses.
            let count = receiver.collection_count();
            let next = match name {
                "Clear" => Some(0),
                "Reserve" => count,
                "Add" if value.is_some() => count.and_then(|n| n.checked_add(1)),
                "Remove" => count.filter(|&n| n == 0),
                _ if count == Some(0) => Some(1),
                _ => None,
            };
            self.record_count(base, next);
        }
        let mut result = Value::new(ty);
        if matches!(name, "ToSet" | "ToDictionary") {
            result.constant = receiver.constant.clone();
        }
        result
    }

    pub(super) fn table_subscript(
        &mut self,
        span: Span,
        base: &Expr,
        receiver: &Value,
        index: &Expr,
        assignment: Option<(AssignOp, &Expr)>,
    ) -> Value {
        let Some((key, Some(value), builder)) = receiver.ty.table() else {
            self.error(
                "E1601",
                span,
                format!("{} 不支持下标，请使用 Contains", receiver.ty),
            );
            self.expr(index);
            if let Some((_, rhs)) = assignment {
                self.expr(rhs);
            }
            return Value::new(Ty::Error);
        };
        if let Some((op, _)) = assignment {
            if !builder {
                self.error(
                    "E1601",
                    span,
                    "字典元素只读，只有 DictionaryBuilder 支持下标赋值",
                );
            } else if op != AssignOp::Set {
                self.error("E1601", span, "字典下标不支持复合赋值，请先取值再用 = 写入");
            } else {
                self.writable(base, receiver, false);
            }
        }
        let mark = self.loans.len();
        self.borrow(base, builder && assignment.is_some());
        let actual = self.expr_expected(index, Some(key));
        self.expect(index.span, key, &actual);
        if let Some((_, rhs)) = assignment {
            let actual = self.expr_expected(rhs, Some(value));
            self.expect(rhs.span, value, &actual);
            if builder {
                self.record_count(base, receiver.collection_count());
            }
        }
        self.end_loans(mark, span);
        self.loans.truncate(mark);
        Value::new(value.clone())
    }

    pub(super) fn collection(
        &mut self,
        span: Span,
        name: &Name,
        refs: &[TypeRef],
        items: &[Expr],
        expected: Option<&Ty>,
    ) -> Value {
        let kind = name.text.as_str();
        let source_kind = match kind {
            "Dictionary" | "DictionaryBuilder" => "Dictionary",
            "Set" | "SetBuilder" => "Set",
            _ => {
                self.error("E1601", name.span, format!("{kind} 不支持集合初始化"));
                return Value::new(Ty::Error);
            }
        };
        let dictionary = source_kind == "Dictionary";
        let arity = if dictionary { 2 } else { 1 };
        let target = if refs.is_empty() {
            match expected {
                Some(Ty::Generic(n, args)) if n == kind && args.len() == arity => {
                    Some(args.clone())
                }
                _ => None,
            }
        } else {
            let Some(types) = self.type_arguments(name.span, arity, refs) else {
                return Value::new(Ty::Error);
            };
            Some(types)
        };
        if items.is_empty() && target.is_none() {
            self.error("E1601", span, format!("空的 {kind} 需要明确类型实参"));
            return Value::new(Ty::Error);
        }

        let source_ty = target.map(|args| Ty::applied(source_kind, args));
        let context = source_ty.as_ref().and_then(Ty::table);
        let mut keys = Element::new(context.map(|(k, _, _)| k));
        let mut values = Element::new(context.and_then(|(_, v, _)| v));
        keys.hint_from(self, items, 0);
        if dictionary {
            values.hint_from(self, items, 1);
        }
        let mut empty_spreads = vec![];
        let mut known = HashMap::new();
        let mut count = Some(0i32);
        let mut key_site = refs.first().map(|r| r.span);
        for item in items {
            match &item.kind {
                ExprKind::Spread(source) => {
                    if source_ty.is_none()
                        && matches!(&source.kind, ExprKind::Collection(n, rs, xs)
                            if n.text == source_kind && rs.is_empty() && xs.is_empty())
                    {
                        empty_spreads.push((item.span, source));
                        continue;
                    }
                    let before = self.errors.len();
                    let source_value = self.spread_source(item.span, source, source_ty.as_ref());
                    match source_value.ty.table() {
                        Some((k, v, false)) if dictionary == v.is_some() => {
                            key_site.get_or_insert(source.span);
                            keys.merge(self, source.span, k);
                            if let Some(v) = v {
                                values.merge(self, source.span, v);
                                if self.errors.len() == before {
                                    self.spread_keys(source, &mut known);
                                }
                                count = count
                                    .and_then(|n| n.checked_add(source_value.collection_count()?));
                            } else if source_value.collection_count() != Some(0) {
                                // A nonempty spread can overlap any previous
                                // or subsequent set member.
                                count = if count == Some(0) && items.len() == 1 {
                                    source_value.collection_count()
                                } else {
                                    None
                                };
                            }
                        }
                        _ if source_value.ty != Ty::Error => self.error(
                            "E1601",
                            source.span,
                            format!("{kind} 只能展开 {source_kind}，实际为 {}", source_value.ty),
                        ),
                        _ => {}
                    }
                }
                ExprKind::Pair(key, value) if dictionary => {
                    key_site.get_or_insert(key.span);
                    let before = self.errors.len();
                    let actual = keys.item(self, key);
                    if self.errors.len() == before
                        && let Some(constant) = self.known_key(key, actual.as_ref())
                    {
                        self.register_key(&mut known, constant, key.span);
                    }
                    values.item(self, value);
                    count = count.and_then(|n| n.checked_add(1));
                }
                ExprKind::Pair(..) => self.error("E1601", item.span, "集合元素不能是键值对"),
                _ if dictionary => self.error("E1601", item.span, "字典项需要键和值"),
                _ => {
                    key_site.get_or_insert(item.span);
                    let actual = keys.item(self, item);
                    if let Some(constant) = self.known_key(item, actual.as_ref()) {
                        if known.insert(constant, item.span).is_none() {
                            count = count.and_then(|n| n.checked_add(1));
                        }
                    } else {
                        count = (items.len() == 1).then_some(1);
                    }
                }
            }
        }
        let key = keys.finish(self);
        let value = values.finish(self);
        let args = key.into_iter().chain(value).collect::<Vec<_>>();
        if args.len() != arity {
            for (site, source) in empty_spreads {
                self.spread_source(site, source, None);
            }
            return Value::new(Ty::Error);
        }
        if !empty_spreads.is_empty() {
            let target = Ty::applied(source_kind, args.clone());
            for (site, source) in empty_spreads {
                self.spread_source(site, source, Some(&target));
            }
        }
        if !self.require_key(&args[0], key_site.unwrap_or(span)) {
            return Value::new(Ty::Error);
        }
        Value {
            constant: count.map(Constant::Count),
            ..Value::new(Ty::applied(kind, args))
        }
    }

    fn register_key(&mut self, seen: &mut HashMap<KnownKey, Span>, key: KnownKey, site: Span) {
        use std::collections::hash_map::Entry;
        match seen.entry(key) {
            Entry::Vacant(entry) => {
                entry.insert(site);
            }
            Entry::Occupied(first) => {
                self.errors.push(
                    Diagnostic::new("E1602", site, "字典初始化中有重复的键")
                        .related(*first.get(), "first_key"),
                );
            }
        }
    }

    // Inspect existing facts and syntax only. Calling expr() again here would
    // duplicate moves, call edges and diagnostics. In particular, Present(true)
    // alone does not tell us which payload is inside Some.
    fn known_key(&self, expr: &Expr, value: Option<&Value>) -> Option<KnownKey> {
        value
            .and_then(KnownKey::scalar)
            .or_else(|| self.literal_key(expr, 0, &mut 16384))
    }

    // Following immutable constructor aliases can expand a small source
    // exponentially (Pair(previous, previous)). Bound this proof just like
    // type substitution. Unproven conflicts are still checked by Add.
    fn literal_key(&self, expr: &Expr, depth: usize, remaining: &mut usize) -> Option<KnownKey> {
        use ExprKind::*;
        if depth > 64 || *remaining == 0 {
            return None;
        }
        *remaining -= 1;
        let mut child = |e: &Expr| self.literal_key(e, depth + 1, remaining);
        match &expr.kind {
            Int(n) => Some(KnownKey::Number(i32::try_from(*n).ok()?)),
            Byte(b) => Some(KnownKey::Number((*b).into())),
            Char(c) => Some(KnownKey::Char(*c)),
            Bool(b) => Some(KnownKey::Bool(*b)),
            String(s) => Some(KnownKey::Text(s.as_str().into())),
            Name(n) if n.text == "None" => Some(KnownKey::Variant("None".into(), None)),
            Name(n) => {
                let local = &self.locals[self.index(n)?];
                if local.rebind {
                    return None;
                }
                KnownKey::scalar(&local.value)
                    .or_else(|| child(initializer(&self.function.body, local.name.span)?))
            }
            Member(base, tag) => {
                self.static_variant(base)?;
                Some(KnownKey::Variant(tag.text.clone(), None))
            }
            Call(callee, args) => {
                if let Member(base, tag) = &callee.kind {
                    self.static_variant(base)?;
                    let [arg] = args.as_slice() else { return None };
                    let payload = child(&arg.expr)?;
                    return Some(KnownKey::Variant(tag.text.clone(), Some(Box::new(payload))));
                }
                let (name, _) = calls::static_name(callee)?;
                if name.text == "Some" {
                    let [arg] = args.as_slice() else { return None };
                    let payload = child(&arg.expr)?;
                    return Some(KnownKey::Variant("Some".into(), Some(Box::new(payload))));
                }
                self.symbols.types.get(name.text.as_str())?;
                let fields = args.iter().map(|a| child(&a.expr)).collect::<Option<_>>()?;
                Some(KnownKey::Record(fields))
            }
            _ => None,
        }
    }

    fn static_variant(&self, base: &Expr) -> Option<()> {
        let (name, _) = calls::static_name(base)?;
        (self.index(name).is_none()
            && (name.text == "Option" || self.symbols.enums.contains_key(name.text.as_str())))
        .then_some(())
    }

    // A spread contributes all provable keys, even if other keys are dynamic.
    // Use the spread site for named sources so two spreads of the same binding
    // are distinguishable. Never chase a rebindable variable or a function call.
    fn spread_keys(&mut self, source: &Expr, seen: &mut HashMap<KnownKey, Span>) {
        let mut stack = vec![(source, None)];
        let mut visited = std::collections::HashSet::new();
        while let Some((expr, at)) = stack.pop() {
            match &expr.kind {
                ExprKind::Name(n) => {
                    let Some(id) = self.index(n) else { continue };
                    let local = &self.locals[id];
                    if !local.rebind
                        && visited.insert(local.name.span)
                        && let Some(init) = initializer(&self.function.body, local.name.span)
                    {
                        stack.push((init, at.or(Some(expr.span))));
                    }
                }
                ExprKind::Collection(_, _, items) => {
                    stack.extend(items.iter().rev().map(|item| (item, at)));
                }
                ExprKind::Spread(inner) => stack.push((inner, at)),
                ExprKind::Pair(key, _) => {
                    if let Some(k) = self.known_key(key, None) {
                        self.register_key(seen, k, at.unwrap_or(key.span));
                    }
                }
                _ => {}
            }
        }
    }
}

// Locate a let by declaration identity, never just by spelling. A binding in
// another block with the same name must not contribute its initializer.
fn initializer(block: &Block, site: Span) -> Option<&Expr> {
    let pos = block.partition_point(|stmt| stmt.span.end <= site.start);
    let stmt = block.get(pos)?;
    if stmt.span.start > site.start {
        return None;
    }
    match &stmt.kind {
        StmtKind::Bind {
            name,
            mutable: false,
            init,
            ..
        } if name.span == site => Some(init),
        StmtKind::Block(b)
        | StmtKind::While { body: b, .. }
        | StmtKind::Foreach { body: b, .. } => initializer(b, site),
        StmtKind::If {
            then_block,
            else_block,
            ..
        } => initializer(then_block, site).or_else(|| initializer(else_block, site)),
        StmtKind::Match(_, arms) => arms.iter().find_map(|arm| initializer(&arm.body, site)),
        _ => None,
    }
}

// All entries share one validated key type. Byte and int have the same
// promoted identity. Char remains distinct even at the same code point.
#[derive(PartialEq, Eq, Hash)]
enum KnownKey {
    Number(i32),
    Char(char),
    Bool(bool),
    Text(std::rc::Rc<str>),
    Variant(String, Option<Box<KnownKey>>),
    Record(Vec<KnownKey>),
}

impl KnownKey {
    fn scalar(value: &Value) -> Option<Self> {
        match (&value.ty, value.constant.as_ref()?) {
            (Ty::Byte | Ty::Int, Constant::Int(n)) => Some(Self::Number(*n)),
            (Ty::Char, Constant::Int(n)) => char::from_u32(*n as u32).map(Self::Char),
            (Ty::Bool, Constant::Bool(b)) => Some(Self::Bool(*b)),
            (Ty::String, Constant::Text(s)) => Some(Self::Text(s.clone())),
            (Ty::Option(_), Constant::Present(false)) => Some(Self::Variant("None".into(), None)),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn main(body: &str) -> String {
        format!("int Main() {{ {body} return 0; }}")
    }

    fn site(source: &str, text: &str) -> Span {
        let start = source.find(text).unwrap();
        Span::new(start, start + text.len())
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
    fn independently_inferred_columns_preserve_spread_and_pair_facts() {
        let source = "Dictionary<int, List<int>> Empty() { return Dictionary {}; }
            int Main() {
                let bytes = Dictionary { b'A': b'a' };
                var b = DictionaryBuilder { ..Dictionary {}, ..bytes, 66: 1 };
                let options = Dictionary { None: [], Some(1): [2] };
                let nested = [Set {}, Set { 7 }];
                let more = SetBuilder { ..Set { b'B' }, 3 };
                let explicit = Dictionary<int, int?> { 1: None };
                b[b'B'] = bytes[b'A'];
                return b[66];
            }";
        let facts = crate::check(source, true).unwrap().facts;
        let dict = |k, v| Ty::applied("Dictionary", vec![k, v]);
        let list = Ty::List(Box::new(Ty::Int));
        let optional = Ty::Option(Box::new(Ty::Int));
        for (text, expected) in [
            ("Dictionary {}", dict(Ty::Int, list.clone())),
            ("..bytes", dict(Ty::Byte, Ty::Byte)),
            ("..Dictionary {}", dict(Ty::Int, Ty::Int)),
            (
                "DictionaryBuilder { ..Dictionary {}, ..bytes, 66: 1 }",
                Ty::applied("DictionaryBuilder", vec![Ty::Int, Ty::Int]),
            ),
            (
                "Dictionary { None: [], Some(1): [2] }",
                dict(optional.clone(), list),
            ),
            ("Set {}", Ty::applied("Set", vec![Ty::Int])),
            ("..Set { b'B' }", Ty::applied("Set", vec![Ty::Byte])),
            (
                "SetBuilder { ..Set { b'B' }, 3 }",
                Ty::applied("SetBuilder", vec![Ty::Int]),
            ),
            ("Dictionary<int, int?> { 1: None }", dict(Ty::Int, optional)),
            ("b[b'B']", Ty::Int),
            ("bytes[b'A']", Ty::Byte),
        ] {
            assert_eq!(facts.types[&site(source, text)], expected, "{text}");
        }
        assert!(!facts.types.contains_key(&site(source, "66: 1")));
    }

    #[test]
    fn methods_keep_nested_options_and_view_arguments() {
        let source = main(
            r#"
            var b = DictionaryBuilder<string, int?>();
            let s = "abc";
            let v = s.ViewBytes(0,1);
            b.Add("k", Some(2));
            b.TryAdd("k", None);
            b.InsertView(v, None);
            b.Insert("k", None);
            b.Upsert("k", Some(1));
            b.Remove("k");
            let snapshot = b.ToDictionary();
            snapshot.TryGetView(v);
            snapshot.TryGet("a");
            snapshot.Get("a");
            var keys = SetBuilder { "abc" };
            keys.Reserve(4);
            keys.Add("k");
            keys.Remove("k");
            keys.ContainsView(v);
            let old = keys.ToSet();
            keys.Clear();
            let newer = Set<string>.From(move keys);
            let frozen = Dictionary<string, int?>.From(move b);
        "#,
        );
        let facts = crate::check(&source, true).unwrap().facts;
        let opt = Ty::Option(Box::new(Ty::Int));
        let nested = Ty::Option(Box::new(opt.clone()));
        let insert = Ty::applied("InsertResult", vec![opt.clone()]);
        for (text, ty) in [
            (r#"b.Add("k", Some(2))"#, Ty::Void),
            (r#"b.TryAdd("k", None)"#, Ty::Bool),
            ("b.InsertView(v, None)", insert.clone()),
            (r#"b.Insert("k", None)"#, insert),
            (r#"b.Upsert("k", Some(1))"#, nested.clone()),
            (r#"b.Remove("k")"#, nested.clone()),
            ("snapshot.TryGetView(v)", nested.clone()),
            (r#"snapshot.TryGet("a")"#, nested),
            (r#"snapshot.Get("a")"#, opt),
            ("keys.Reserve(4)", Ty::Void),
            (r#"keys.Add("k")"#, Ty::Bool),
            (r#"keys.Remove("k")"#, Ty::Bool),
            ("keys.ContainsView(v)", Ty::Bool),
            ("keys.Clear()", Ty::Void),
        ] {
            assert_eq!(facts.types[&site(&source, text)], ty, "{text}");
        }
    }

    #[test]
    fn duplicate_constants_keep_the_first_site_and_dynamic_expressions_run_once() {
        let source = main("let d = DictionaryBuilder { b'A': 1, 65: 2, 64 + 1: 3 };");
        let errors = crate::check(&source, true).unwrap_err();
        assert_eq!(errors.len(), 2, "{errors:?}");
        for (d, duplicate) in errors.iter().zip(["65", "64 + 1"]) {
            assert_eq!(d.code, "E1602");
            assert_eq!(d.primary, site(&source, duplicate));
            assert_eq!(d.related[0].0, site(&source, "b'A'"));
        }
        let source = r#"key type Id { string Text; }
            key enum Token { Id(Id), End }
            int Main() {
                let first = Token.Id(Id("名"));
                let keys = Dictionary { first: 1, Token.End: 2 };
                let copy = Dictionary { ..keys, Token.Id(Id("名")): 3 };
                return 0;
            }"#;
        let d = reject(source, "E1602");
        assert_eq!(d.primary.start, source.rfind("Token.Id").unwrap());
        assert_eq!(d.related[0].0.start, source.find("..keys").unwrap() + 2);
        let states = main("let d = Dictionary { None: 0, Some(None): 1, Some(Some(0)): 2 };");
        crate::check(&states, true).unwrap();
        reject(
            &states.replace("Some(Some(0))", "Option<int?>.Some(None)"),
            "E1602",
        );
        let source = "int N() { return 1; }
            Dictionary<int, int> Make() { return Dictionary { N(): N() }; }
            int Main() {
                let d = Dictionary { N(): N(), ..Make(), N(): N() };
                let s = Set { N(), N() };
                return Make()[N()];
            }";
        let facts = crate::check(source, true).unwrap().facts;
        assert_eq!(facts.calls["Make"].len(), 2);
        let calls: Vec<_> = facts.calls["Main"]
            .iter()
            .map(|(name, _)| name.as_str())
            .collect();
        assert_eq!(calls, ["N", "N", "Make", "N", "N", "N", "N", "Make", "N"]);
    }

    #[test]
    fn only_postconditions_known_on_success_can_determine_count() {
        let src = main(
            "var b = DictionaryBuilder<int, int>(); b.Add(1, 7); b.Reserve(30);
            b[1] = 8; let values = [10, 20]; values[b.Count];",
        );
        crate::check(&src, true).unwrap();
        reject(&src.replace("[10, 20]", "[10]"), "E1302");
        crate::check(
            &src.replace("b[1] = 8;", "b.Remove(1);")
                .replace("[10, 20]", "[10]"),
            true,
        )
        .unwrap();
        reject(&main("let s = Set { 3, 3, 3 }; [0][s.Count];"), "E1302");
    }

    #[test]
    fn writes_require_exclusive_access_until_the_final_argument() {
        crate::check(
            &main("var b = DictionaryBuilder { 1: 2 }; b.Insert(1, b[1]);"),
            true,
        )
        .unwrap();
        for (body, code) in [
            ("let b = SetBuilder { 1 }; b.Add(2);", "E0202"),
            ("let b = DictionaryBuilder { 1: 2 }; b[1] = 3;", "E0202"),
            ("var b = Dictionary { 1: 2 }; b[1] = 3;", "E1601"),
            ("var b = DictionaryBuilder { 1: 2 }; b[1] += 3;", "E1601"),
            (
                "var b = DictionaryBuilder { 1: 2 }; b[b.Count] = 3;",
                "E0204",
            ),
            (
                "var b = DictionaryBuilder { 1: 2 }; b[1] = b.Get(1);",
                "E0204",
            ),
            (
                "var b = DictionaryBuilder { 1: 2 }; b.Insert(1, b.Remove(1) ?? 0);",
                "E0204",
            ),
            (
                "var b = SetBuilder { 1 }; foreach (let k in b) { b.Reserve(4); }",
                "E0204",
            ),
            (
                "var b = SetBuilder { 1 }; let s = Set<int>.From(b);",
                "E0206",
            ),
            (
                "var b = SetBuilder { 1 }; Set<int>.From(move b); b.Clear();",
                "E0205",
            ),
        ] {
            reject(&main(body), code);
        }
        let source = "unique mutable type Holder { mut SetBuilder<int> A; mut SetBuilder<int> B; }
            void Fill(mut Holder h) {
                foreach (let k in h.A) { h.B.Add(k); }
                h.A.Add(h.B.Count);
            }
            int Main() { return 0; }";
        crate::check(source, true).unwrap();
        let d = reject(&source.replace("h.B.Add(k)", "h.A.Add(k)"), "E0204");
        assert_eq!(d.paths[0].0, "h.A");
        assert_eq!(d.paths[1].1, "write");
    }

    #[test]
    fn reject_invalid_sources_and_incompatible_calls() {
        for (body, code) in [
            ("let a = Dictionary {};", "E1601"),
            ("let a = SetBuilder { ..SetBuilder { 1 } };", "E1601"),
            ("let a = Dictionary { ..Set { 1 } };", "E1601"),
            (
                "let a = Dictionary { 1: 2, ..Dictionary { 2: false } };",
                "E0104",
            ),
            ("let a = Set<byte> { 1 };", "E0104"),
            ("let a = Dictionary<int, int> { 1: false };", "E0104"),
            ("let a = Dictionary<int> { 1: 2 };", "E1001"),
            ("let a = Dictionary { 1: SetBuilder { 2 } };", "E1001"),
            ("let a = Dictionary { 1: \"abc\".ViewBytes(0,1) };", "E1001"),
            ("let a = Set { [1] };", "E1501"),
            ("let a = Set { 1 }; a[1];", "E1601"),
            ("let a = Set { 1 }; a.Capacity;", "E1601"),
            ("var a = SetBuilder<int>(); a.Reserve(-1);", "E1601"),
            ("var a = SetBuilder<int>(); a.Clear(1);", "E0109"),
            (
                "var a = DictionaryBuilder<int, int>(); a.TryGetView(\"a\".ViewBytes(0,1));",
                "E1601",
            ),
            (
                "var a = DictionaryBuilder<string, int>(); a.InsertView(\"a\", 1);",
                "E0104",
            ),
            (
                "var a = DictionaryBuilder<string, int>(); a[1] = 0;",
                "E0104",
            ),
        ] {
            reject(&main(body), code);
        }
    }
}
