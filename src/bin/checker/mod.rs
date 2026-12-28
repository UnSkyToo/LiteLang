//! Semantic events v1. Keep source identity separate from specialized symbols.
//! Each target produces its own ordered evidence before any rows are shared.
use lite::{
    analysis::Analysis,
    ast::*,
    diag::Diagnostic,
    facts::Facts,
    names::{self, Index, Symbol, Usage},
    type_pool::{Conversion, Status},
    workspace::Snapshot,
};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashMap},
    io::{self, Write},
};

mod calls;
mod flow;
mod instances;
mod syntax;
#[cfg(test)]
mod tests;

const EVENTS: [&str; 13] = [
    "Declaration",
    "Body",
    "Expression",
    "Conversion",
    "Binding",
    "Call",
    "Capture",
    "Access",
    "Cleanup",
    "Instance",
    "CallEdge",
    "Effects",
    "Diagnostic",
];

fn mode(m: Mode) -> &'static str {
    match m {
        Mode::Read => "read",
        Mode::Move => "move",
        Mode::Mut => "mut",
    }
}
fn permission(mutable: bool) -> &'static str {
    if mutable { "mut" } else { "read" }
}
fn contains(outer: Span, inner: Span) -> bool {
    outer.file == inner.file && outer.start <= inner.start && inner.end <= outer.end
}

fn label<'a>(s: &'a Snapshot, target: &'a str) -> &'a str {
    if s.request.project {
        target
    } else {
        &s.targets[target]
    }
}

// Store compact serialized fields, not a JSON object tree for the whole project.
// Compare a complete per-file sequence, so neither repeated operations nor their
// order can be lost by merging shared source files.
#[derive(PartialEq, Eq)]
struct Row {
    start: usize,
    end: usize,
    blocked: bool,
    fields: Vec<u8>,
}
type Series = BTreeMap<(&'static str, FileId), Vec<Row>>;

#[derive(Default)]
struct Rows {
    series: Series,
    incomplete: bool,
}

impl Rows {
    fn add(&mut self, event: &'static str, span: Span, data: Value) {
        let blocked = data.get("status").is_some_and(|v| v == "blocked");
        self.incomplete |= data.get("status").is_some_and(|v| v != "known");
        let fields = serde_json::to_vec(&data).expect("event fields");
        self.series
            .entry((event, span.file))
            .or_default()
            .push(Row {
                start: span.start,
                end: span.end,
                blocked,
                fields,
            });
    }
}

struct View<'a> {
    analysis: &'a Analysis,
    s: &'a Snapshot,
    target: &'a str,
    program: &'a Program,
    facts: &'a Facts,
    errors: &'a [Diagnostic],
    index: &'a Index,
    symbols: HashMap<Span, &'a Symbol>,
    uses: HashMap<Span, &'a Usage>,
    functions: HashMap<Span, &'a Function>,
    records: HashMap<&'a str, &'a TypeDecl>,
    operands: HashMap<Span, (Status, Option<Conversion>)>,
    syntax: syntax::Syntax<'a>,
}

impl<'a> View<'a> {
    fn new(a: &'a Analysis, target: &'a str, index: &'a Index) -> Self {
        let s = &a.snapshot;
        let (program, facts) = a.evidence(target).expect("target analysis");
        let selected = |site: Span| {
            s.files
                .get(site.file)
                .is_some_and(|file| file.targets.iter().any(|t| t == target))
        };
        let symbols = index
            .symbols
            .iter()
            .filter(|d| selected(d.span))
            .map(|d| (d.span, d))
            .collect();
        let uses = index
            .uses
            .iter()
            .filter(|u| selected(u.span))
            .map(|u| (u.span, u))
            .collect();
        let functions = program
            .functions
            .iter()
            .chain(program.types.iter().flat_map(|t| &t.methods))
            .chain(program.interfaces.iter().flat_map(|i| &i.methods))
            .map(|f| (f.name.span, f))
            .collect();
        let mut operands = HashMap::new();
        let errors = &a.target_diagnostics[target];
        let dependency_failure = !errors.is_empty() && errors.iter().all(|d| d.code == "E0501");
        for (_, body) in a.types.bodies(target) {
            for (id, v) in body.operands() {
                let mut status = a
                    .operand_status(target, id)
                    .expect("operand belongs to this target");
                // The final link policy may reject an otherwise well-typed
                // program. That proof cannot invalidate the operands it used.
                if dependency_failure {
                    status = v.status;
                }
                operands.insert(v.site, (status, body.conversion(id)));
            }
        }
        Self {
            analysis: a,
            s,
            target,
            program,
            facts,
            errors,
            index,
            symbols,
            uses,
            functions,
            records: program
                .types
                .iter()
                .map(|t| (t.name.text.as_str(), t))
                .collect(),
            operands,
            syntax: syntax::Syntax::collect(program, facts),
        }
    }

    fn reference(&self, site: Span, kind: &str) -> Value {
        let mut loc = self.s.location(site);
        loc["module"] = json!(self.s.files[site.file].module);
        loc["kind"] = json!(kind);
        loc
    }

    fn definition(&self, site: Span) -> Value {
        if let Some(d) = self.symbols.get(&site) {
            self.reference(site, &d.kind)
        } else if self.facts.lambdas.contains_key(&site) {
            self.reference(site, "lambda")
        } else {
            Value::Null
        }
    }

    fn resolved(&self, site: Span) -> Option<Span> {
        if let Some(&decl) = self.facts.resolved.get(&site) {
            return self.symbols.contains_key(&decl).then_some(decl);
        }
        let usage = self.uses.get(&site)?;
        // Only static name resolution is shared. Deferred uses require THIS
        // target's type evidence even if Analysis completed its consensus index.
        if usage.state == "deferred" {
            return None;
        }
        let decl = self.index.symbols.get(usage.definition?)?.span;
        self.symbols.contains_key(&decl).then_some(decl)
    }

    fn rows(mut self) -> Rows {
        let mut rows = Rows::default();
        // A local whose declared callback signature is known can still have
        // a rejected initializer. Preserve that signature, but never imply
        // that its dependent invocation has an executable target.
        for site in self.instances(&mut rows) {
            if let Some((status, conversion)) = self.operands.get_mut(&site)
                && *status == Status::Known
            {
                *status = Status::Blocked;
                *conversion = None;
            }
        }
        self.declarations(self.index, &mut rows);
        self.bodies(&mut rows);
        self.expressions(&mut rows);
        self.bindings(self.index, &mut rows);
        self.flow(&mut rows);
        for (&(event, _), items) in &mut rows.series {
            if !matches!(event, "Access" | "Cleanup") {
                items.sort_by_key(|r| (r.start, r.end));
            }
        }
        rows
    }
}

pub(super) fn write(a: &Analysis, count_only: bool, out: &mut impl Write) -> io::Result<u8> {
    let s = &a.snapshot;
    let index = names::bind(s);
    let mut groups = BTreeMap::<_, Vec<(Vec<Row>, Vec<&str>)>>::new();
    let mut failed = !a.ok();
    let mut targets = vec![];
    for target in &s.selected {
        let name = label(s, target);
        targets.push(name);
        let rows = View::new(a, target, &index).rows();
        failed |= rows.incomplete;
        for (key, series) in rows.series {
            let entries = groups.entry(key).or_default();
            if let Some((_, names)) = entries.iter_mut().find(|(rows, _)| *rows == series) {
                names.push(name);
            } else {
                entries.push((series, vec![name]));
            }
        }
    }
    let mut counts = BTreeMap::new();
    let mut blocked = 0;
    for event in EVENTS {
        let count = counts.entry(event).or_insert(0usize);
        for (id, file) in s.files.iter().enumerate() {
            for (rows, names) in groups.remove(&(event, id)).into_iter().flatten() {
                *count += rows.len();
                if event == "Binding" {
                    blocked += rows.iter().filter(|r| r.blocked).count();
                }
                if count_only {
                    continue;
                }
                let head = json!({"event":event,"file":file.path,"targets":names}).to_string();
                for row in rows {
                    write!(
                        out,
                        "{},\"start\":{},\"end\":{},",
                        &head[..head.len() - 1],
                        row.start,
                        row.end
                    )?;
                    out.write_all(&row.fields[1..])?;
                    out.write_all(b"\n")?;
                }
            }
        }
    }
    // Keep exactly the seed's truncation and diagnostic identities. Only
    // presentation of the final ordering differs from the query interface.
    let reports = lite::report::diagnostics_v2(a);
    let mut diagnostics = a
        .diagnostics
        .iter()
        .zip(reports.as_array().expect("reports"))
        .collect::<Vec<_>>();
    diagnostics.sort_by_key(|(d, _)| {
        (
            &s.files[d.primary.file].path,
            d.primary.start,
            d.code,
            d.primary.end,
        )
    });
    counts.insert("Diagnostic", diagnostics.len());
    if !count_only {
        for (d, report) in diagnostics {
            let mut row = s.location(d.primary);
            row["event"] = json!("Diagnostic");
            row["code"] = json!(d.code);
            row["reason"] = report["reason"].clone();
            row["targets"] = json!(
                report["targets"]
                    .as_array()
                    .expect("targets")
                    .iter()
                    .map(|name| label(s, name.as_str().expect("target name")))
                    .collect::<Vec<_>>()
            );
            row["related"] = Value::Array(
                d.related
                    .iter()
                    .map(|(site, _)| s.location(*site))
                    .collect(),
            );
            writeln!(out, "{row}")?;
        }
    }
    let pool = a.types.statistics();
    let stats = json!({"types":pool["types"],"type_args":pool["type_args"],
        "hits":pool["type_hits"],"blocks":pool["blocks"]});
    let summary = json!({"event":"Summary","version":1,"phase":"check","targets":targets,
        "status":if failed {"error"} else {"ok"},"files":s.files.len(),"counts":counts,
        "errors":counts["Diagnostic"],"blocked":blocked,"truncated":a.truncated,"stats":stats});
    writeln!(out, "{summary}")?;
    out.flush()?;
    Ok(u8::from(failed))
}
