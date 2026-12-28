use super::*;

impl View<'_> {
    pub(super) fn captures(&self, out: &mut Value) {
        let focus = self.selected.value();
        let mut rows = vec![];
        let mut lambdas: Vec<_> = self.facts.captures.iter().collect();
        lambdas.sort_by_key(|(s, _)| **s);
        for (&site, captures) in lambdas {
            if !contains(focus, site)
                && !contains(site, focus)
                && self
                    .selected
                    .call
                    .is_none_or(|(_, c)| !c.args.iter().any(|arg| arg.expr.span == site))
            {
                continue;
            }
            let call = self
                .tree
                .calls
                .values()
                .find(|c| c.args.iter().any(|arg| arg.expr.span == site));
            for capture in captures {
                let invalid = self.errors.iter().any(|d| {
                    contains(site, d.primary)
                        && (contains(d.primary, capture.name.span)
                            || d.related_site("binding_declaration") == Some(capture.definition))
                });
                let mut row = json!({"status":if invalid {"error"} else {"known"},
                    "lambda":self.loc(site),"site":self.loc(capture.name.span),
                    "name":capture.name.text,"definition":self.loc(capture.definition),"mode":mode(capture.mode),
                    "type":capture.ty.to_string()});
                if let Some(c) = call {
                    row["borrow_until"] = self.loc(c.span);
                }
                rows.push(row);
            }
            for d in self
                .errors
                .iter()
                .filter(|d| d.code == "E1702" && d.related_site("lambda") == Some(site))
            {
                if let Some(declaration) = d.related_site("binding_declaration")
                    && !captures.iter().any(|c| c.definition == declaration)
                    && self.facts.resolved.get(&d.primary) == Some(&declaration)
                {
                    rows.push(json!({"status":"error","reason":"missing_capture",
                        "lambda":self.loc(site),"site":self.loc(d.primary),"definition":self.loc(declaration),
                        "name":self.a.snapshot.text(d.primary)}));
                }
            }
        }
        if !rows.is_empty() {
            out["captures"] = Value::Array(rows);
        }
    }

    pub(super) fn ownership(&self, out: &mut Value, evidence: &mut Vec<Value>) {
        let s = self.selected;
        let focus = s.value();
        let def = s.name.and_then(|key| self.definition(key));
        let scope = s.call.map_or(focus, |(_, call)| call.span);
        let problem = self.problem.filter(|d| {
            d.code.starts_with("E02")
                || matches!(d.code, "E0901" | "E0902" | "E1503" | "E1702" | "E1703")
        });
        let mut sources = BTreeSet::new();
        if let Some(d) = problem {
            sources.insert(d.primary);
            sources.extend(d.related.iter().map(|(site, _)| *site));
            if let Some(moved) = d.related_site("moved_here") {
                let back = d.related_site("loop_back_edge");
                evidence.push(json!({"rule":if back.is_some() {"previous_iteration_move"} else {"move"},"site":self.loc(moved)}));
                if let Some(site) = back {
                    evidence.push(json!({"rule":"loop_back_edge","site":self.loc(site)}));
                }
                evidence.push(json!({"rule":if back.is_some() {"current_iteration_use"} else {"use_after_move"},
                    "site":self.loc(d.primary)}));
            }
            for (path, access, site) in &d.paths {
                let mut step = json!({"rule":"conflicting_access","path":path,"mode":access,"site":self.loc(*site)});
                if let Some(end) = self
                    .facts
                    .accesses
                    .iter()
                    .find(|a| a.site == *site && a.action == "release")
                    .and_then(|a| a.related)
                {
                    step["borrow_until"] = self.loc(end);
                }
                evidence.push(step);
            }
        }
        let mut events = vec![];
        let mut state = None;
        for access in &self.facts.accesses {
            if !contains(scope, access.site)
                && !sources.contains(&access.site)
                && !(def == Some(access.definition) && s.role == "declaration")
            {
                continue;
            }
            if matches!(access.action, "possibly_moved" | "moved") && contains(focus, access.site) {
                state = Some(access.action);
            }
            let mut row = json!({"action":access.action,"site":self.loc(access.site),"definition":self.loc(access.definition),"path":access.path});
            if let Some(related) = access.related {
                row["related"] = self.loc(related);
            }
            events.push(row);
        }
        let mut info = json!({"status":if problem.is_some() {"error"} else if events.is_empty() {"unchecked"} else {"known"}});
        if let Some(state) = state {
            info["state"] = json!(state);
        }
        if let Some(def) = def {
            info["definition"] = self.loc(def);
            if let Some((_, _, mutable)) = self.tree.locals.get(&def) {
                info["mutable_binding"] = json!(mutable);
            }
        }
        if let Some((_, c)) = s.call
            && let Some(arg) = c.args.iter().find(|arg| arg.expr.span == focus)
        {
            info["argument_mode"] = json!(mode(arg.mode));
        }
        if let Some(d) = problem {
            info["code"] = json!(d.code);
        }
        out["ownership"] = info;
        out["accesses"] = Value::Array(events);
        out["cleanups"] = Value::Array(
            self.facts
                .cleanups
                .iter()
                .filter(|item| {
                    def == Some(item.definition)
                        || contains(scope, item.site)
                        || contains(scope, item.definition)
                })
                .map(|item| {
                    json!({"exit":item.exit,"action":item.action,"site":self.loc(item.site),
                "definition":self.loc(item.definition)})
                })
                .collect(),
        );
    }
}
