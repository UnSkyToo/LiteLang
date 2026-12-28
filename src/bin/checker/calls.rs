use super::*;

struct Candidate {
    site: Option<Span>,
    declaration: Value,
    contracts: Vec<Value>,
}

impl View<'_> {
    fn candidate(&self, name: Span) -> Candidate {
        let mut origins = self.facts.contracts.get(&name).cloned().unwrap_or_default();
        origins.sort_by_key(|s| (&self.s.files[s.file].path, s.start, s.end));
        origins.dedup();
        let site = match origins.as_slice() {
            [] => self.resolved(name),
            [only] => Some(*only),
            _ => None,
        };
        let declaration = if let Some(decl) = site {
            self.definition(decl)
        } else if origins.is_empty()
            && !self.errors.iter().any(|d| {
                d.primary == name && matches!(d.code, "E0108" | "E1301" | "E1601")
                    || d.code == "E1601"
                        && self.syntax.member_calls.get(&name) == Some(&d.primary)
                        && !self.facts.receiver_modes.contains_key(&d.primary)
            })
            && let Some(builtin) = self
                .facts
                .builtins
                .get(&name)
                .or_else(|| self.uses.get(&name)?.builtin.as_ref())
        {
            // Builtins use the stable resolver spelling, including the
            // receiver's type for instance members in the historical corpus.
            let receiver = self
                .syntax
                .receivers
                .get(&name)
                .and_then(|b| self.facts.types.get(b));
            if let Some(ty) = receiver
                && let Some((base, member)) = builtin.rsplit_once('.')
            {
                let ty = if let Ty::Option(t) = ty {
                    t.as_ref()
                } else {
                    ty
                };
                if base == ty.to_string() {
                    json!({"builtin":format!("{}.{member}",self.ty(ty))})
                } else {
                    json!({"builtin":builtin})
                }
            } else {
                json!({"builtin":builtin})
            }
        } else {
            Value::Null
        };
        let contracts = origins.iter().map(|&o| self.definition(o)).collect();
        Candidate {
            site,
            declaration,
            contracts,
        }
    }
    pub(super) fn bindings(&self, index: &Index, rows: &mut Rows) {
        for u in &index.uses {
            if !self.uses.contains_key(&u.span) {
                continue;
            }
            let blocked_receiver = u.reason == "dependency_error"
                && self.syntax.receivers.get(&u.span).is_some_and(|receiver| {
                    self.facts.types.get(receiver) == Some(&Ty::Error)
                        && self
                            .errors
                            .iter()
                            .any(|d| d.code == "E0103" && contains(*receiver, d.primary))
                });
            if !blocked_receiver && u.state != "deferred" {
                continue;
            }
            let c = self.candidate(u.span);
            // A conflict is diagnosed at the bound, not necessarily the
            // member token. Only compatible contracts get a dispatch record.
            let conflicting = c.contracts.len() > 1
                && !self
                    .syntax
                    .member_calls
                    .get(&u.span)
                    .is_some_and(|site| self.facts.dispatch.contains_key(site));
            let known = !c.declaration.is_null()
                || !conflicting
                    && !c.contracts.is_empty()
                    && c.contracts.iter().all(|item| !item.is_null());
            rows.add(
                "Binding",
                u.span,
                json!({"role":u.role,"declaration":c.declaration,
                "contracts":c.contracts,"status":if known {"known"} else {"blocked"},
                "reason":if known {""} else if conflicting {"constraint"} else if blocked_receiver {"receiver_type"} else {u.reason.as_str()}}),
            );
        }
    }

    fn field_mode(&self, field: &Field) -> &'static str {
        let ty = &field.ty.ty;
        let unique = matches!(ty, Ty::Builder | Ty::ListBuilder(_))
            || matches!(ty.table(), Some((_, _, true)))
            || matches!(ty,Ty::Named(key)|Ty::Generic(key,_) if self.records.get(key.as_str()).is_some_and(|d|d.unique));
        if unique { "move" } else { "read" }
    }

    // An explicit constructor can have a fully identified signature but
    // fail the later capability check. Keep it on Call, never on Expression.
    fn failed_constructor(&self, e: &Expr) -> Option<Ty> {
        use ExprKind::*;
        let (name, refs, shared) = match &e.kind {
            SharedGeneric(n, ts, _) => (n, ts, true),
            Call(head, _) => {
                let Generic(base, refs) = &head.kind else {
                    return None;
                };
                let Name(n) = &base.kind else { return None };
                (n, refs, false)
            }
            _ => return None,
        };
        let arity = match name.text.as_str() {
            "Dictionary" | "DictionaryBuilder" => 2,
            "Set" | "SetBuilder" => 1,
            key => self.records.get(key)?.type_params.len(),
        };
        if arity != refs.len()
            || !self.errors.iter().any(|d| {
                matches!(d.code, "E1501" | "E1502")
                    && (d.primary == name.span || refs.iter().any(|r| r.span == d.primary))
            })
        {
            return None;
        }
        let pool = &self.analysis.types;
        if !refs.iter().all(|r| {
            pool.syntax_nodes(self.target)
                .any(|(_, node)| node.site == r.span && node.ty.is_some())
        }) {
            return None;
        }
        let args = refs.iter().map(|r| r.ty.clone()).collect();
        Some(if shared {
            Ty::Shared(
                SharedTarget {
                    name: name.text.clone(),
                    args,
                },
                false,
            )
        } else {
            Ty::applied(&name.text, args)
        })
    }

    fn signature_type(&self, site: Span, f: &Function, pattern: &Ty, args: &[Ty]) -> String {
        if self
            .errors
            .iter()
            .any(|d| d.code == "E1003" && contains(site, d.primary))
        {
            return String::new();
        }
        let owner = self
            .program
            .types
            .iter()
            .map(|t| (&t.methods, &t.type_params))
            .chain(
                self.program
                    .interfaces
                    .iter()
                    .map(|i| (&i.methods, &i.type_params)),
            )
            .find(|(methods, _)| methods.iter().any(|m| m.name.span == f.name.span))
            .map_or(&[][..], |(_, params)| params.as_slice());
        let parameters = owner
            .iter()
            .chain(&f.type_params)
            .cloned()
            .collect::<Vec<_>>();
        // An unsolved parameter belongs to the callee. Never report its
        // spelling as an actual type in the caller's environment. Parts of
        // the signature independent of the missing substitution survive.
        if let Some(missing) = parameters.get(args.len()..)
            && !missing.is_empty()
            && pattern.substitute(missing, &vec![Ty::Error; missing.len()]) != *pattern
        {
            return String::new();
        }
        self.ty(&pattern.substitute(&parameters, args))
    }

    pub(super) fn call(&self, e: &Expr, rows: &mut Rows) {
        use ExprKind::*;
        let site = e.span;
        let (name, base, callee, record) = match &e.kind {
            Call(head, _) => {
                let target = if let Generic(t, _) = &head.kind {
                    t.as_ref()
                } else {
                    head
                };
                let (name, base, record) = match &target.kind {
                    Name(n) => (
                        n.span,
                        None,
                        if self.facts.indirect.contains(&site) {
                            None
                        } else {
                            self.records.get(n.text.as_str())
                        },
                    ),
                    Member(b, m) | OptionalMember(b, m) => (m.span, Some(b.as_ref()), None),
                    _ => (target.span, None, None),
                };
                (name, base, Some(head.as_ref()), record)
            }
            Shared(n, _) | SharedGeneric(n, _, _) => {
                (n.span, None, None, self.records.get(n.text.as_str()))
            }
            _ => unreachable!(),
        };
        let receiver = base.and_then(|b| self.facts.types.get(&b.span)).map(|ty| {
            if let Ty::Option(inner) = ty
                && callee.is_some_and(|c| matches!(c.kind, OptionalMember(..)))
            {
                inner.as_ref()
            } else {
                ty
            }
        });
        let mut c = self.candidate(name);
        if let Some(d) = record
            && d.name.span.file != FileId::MAX
        {
            c.declaration = self.definition(d.name.span);
        }
        let contract = if self.facts.dispatch.contains_key(&site) {
            self.facts
                .contracts
                .get(&name)
                .and_then(|sites| sites.first())
                .copied()
        } else {
            None
        };
        let function = c
            .site
            .or(contract)
            .and_then(|decl| self.functions.get(&decl));
        let signature = callee.and_then(|head| match self.facts.types.get(&head.span) {
            Some(Ty::Function(sig)) => Some(sig),
            _ => None,
        });
        let modes = if let Some(f) = function {
            f.params.iter().map(|p| mode(p.mode)).collect()
        } else if let Some(sig) = signature {
            sig.params.iter().map(|(m, _)| mode(*m)).collect()
        } else if let Some(d) = record {
            // Unique fields consume even a fresh temporary with no explicit move.
            d.fields
                .iter()
                .map(|field| self.field_mode(field))
                .collect()
        } else if let Some(builtin) = c.declaration["builtin"].as_str() {
            builtin_modes(builtin)
        } else if let Some(decl) = c.site
            && let Some(variant) = self
                .program
                .enums
                .iter()
                .flat_map(|en| &en.variants)
                .find(|v| v.name.span == decl)
        {
            vec!["read"; usize::from(variant.payload.is_some())]
        } else {
            vec![]
        };
        let actual = self.facts.types.get(&site);
        let candidate = (actual == Some(&Ty::Error))
            .then(|| self.failed_constructor(e))
            .flatten();
        let result = candidate.as_ref().or(actual);
        let args = self
            .facts
            .type_args
            .get(&site)
            .map(Vec::as_slice)
            .unwrap_or_default();
        let owner = self
            .facts
            .owner_arity
            .get(&site)
            .copied()
            .unwrap_or_default();
        let (owner, method) = args.split_at(owner.min(args.len()));
        let mut owners = self.types(owner);
        if owners.is_empty() && function.is_none() {
            // A constructor or static factory has no method substitution.
            let applied = receiver.or(result);
            if record.is_some()
                || base.is_some()
                || self.uses.get(&name).is_some_and(|u| u.role == "construct")
            {
                owners = match applied {
                    Some(Ty::Generic(_, args) | Ty::Shared(SharedTarget { args, .. }, _)) => {
                        self.types(args)
                    }
                    Some(Ty::Option(t) | Ty::List(t) | Ty::ListView(t) | Ty::ListBuilder(t)) => {
                        vec![self.ty(t)]
                    }
                    _ => vec![],
                };
            }
        }
        let receiver_mode = self
            .facts
            .receiver_modes
            .get(&site)
            .copied()
            .map(mode)
            .unwrap_or_else(|| permission(function.is_some_and(|f| f.mutable)));
        let valid = self.valid_invocation(site);
        let mut result_type = self.optional(result);
        let mut throws = self.optional(self.facts.throws.get(&site));
        if let Some(f) = function {
            // A bad argument list or unhandled error can invalidate a value
            // while leaving a known candidate signature.
            if result_type.is_empty() {
                result_type = self.signature_type(site, f, &f.ret.ty, args);
            }
            if throws.is_empty()
                && let Some(error) = &f.throws
            {
                throws = self.signature_type(site, f, &error.ty, args);
            }
        } else if let Some(sig) = signature
            && result_type.is_empty()
        {
            result_type = self.ty(&sig.ret);
        }
        rows.add(
            "Call",
            site,
            json!({"declaration":c.declaration,"contracts":c.contracts,
            "receiver_type":self.optional(receiver),"receiver_mode":receiver_mode,
            "owner_arguments":owners,"type_arguments":self.types(method),
            "modes":modes,"result_type":result_type,"throws":throws,"valid":valid}),
        );
    }
}

// Builtin operations have no Function node. Report the formal arity even
// when the actual list is invalid.
fn builtin_modes(name: &str) -> Vec<&'static str> {
    if name == "Set" {
        return vec![];
    }
    let method = name.rsplit('.').next().unwrap_or(name);
    match method {
        "From" => vec!["move"],
        "Add" if name.starts_with("DictionaryBuilder<") => vec!["read"; 2],
        "Set" | "TryAdd" | "Insert" | "InsertView" | "Upsert" | "ViewBytes" | "SliceBytes"
        | "View" | "Slice" | "IsValidRange" => vec!["read"; 2],
        "Some" | "Existing" | "print" | "FromInt" | "Get" | "TryGet" | "IsValidIndex" | "Add"
        | "Reserve" | "Append" | "AppendChar" | "IsBoundary" | "Equals" | "ByteAt"
        | "CharAtByte" | "Contains" | "ContainsKey" | "ContainsView" | "TryGetView" => vec!["read"],
        "Remove" if name.starts_with("DictionaryBuilder<") || name.starts_with("SetBuilder<") => {
            vec!["read"]
        }
        "KeyValuePair" => vec!["read"; 2],
        "ByteError" | "ScalarError" => vec!["read"],
        _ => vec![],
    }
}
