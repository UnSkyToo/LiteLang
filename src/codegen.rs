//! LLVM text backend for checked LiteLang programs.
//!
//! Every owned value has a stack slot. Bindings and temporaries share a LIFO
//! cleanup stack. A child expression is cleaned up only after its parent has
//! taken a copy or received ownership. All slots live in the entry block.
use crate::ast::*;
use crate::facts::Facts;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;

mod expr;
mod stmt;
#[cfg(test)]
mod tests;

type IrResult<T> = Result<T, String>;

const PRELUDE: &str = r#"target triple = "x86_64-pc-windows-msvc"

declare void @lite_retain(ptr)
declare void @lite_release(ptr)
declare ptr @lite_concat(ptr, ptr)
declare ptr @lite_int(i32)
declare ptr @lite_bool(i32)
declare i32 @lite_equal(ptr, ptr)
declare i32 @lite_bytes(ptr)
declare i32 @lite_runes(ptr)
declare void @lite_print(ptr)
declare ptr @lite_builder()
declare void @lite_append(ptr, ptr)
declare ptr @lite_finish(ptr)
declare void @lite_drop(ptr)
declare void @lite_panic(i32, i32, i32) noreturn
declare { i32, i1 } @llvm.sadd.with.overflow.i32(i32, i32)
declare { i32, i1 } @llvm.ssub.with.overflow.i32(i32, i32)
declare { i32, i1 } @llvm.smul.with.overflow.i32(i32, i32)
"#;

const GC: &str = r#"
%Root = type { ptr, ptr }
%Layout = type { i64, i64, ptr, i64, ptr }
declare ptr @lite_gc_alloc(ptr)
declare void @lite_gc_push(ptr, ptr)
declare void @lite_gc_pop(ptr)
"#;

fn llvm(ty: &Ty) -> String {
    match ty {
        Ty::Void => "void".into(),
        Ty::Int => "i32".into(),
        Ty::Bool => "i1".into(),
        Ty::Named(name) => format!("%T.{name}"),
        Ty::String | Ty::Builder | Ty::Shared(..) | Ty::Null => "ptr".into(),
        Ty::Error => unreachable!("checked type"),
    }
}

pub fn emit(
    program: &Program,
    facts: &Facts,
    reachable: &BTreeSet<String>,
    source: &str,
    instrumented: bool,
) -> Result<String, String> {
    let gc = reachable
        .iter()
        .any(|key| facts.shared.get(key).is_some_and(|uses| !uses.is_empty()));
    let mut module = Module {
        facts,
        source,
        line_starts: std::iter::once(0)
            .chain(source.match_indices('\n').map(|(index, _)| index + 1))
            .collect(),
        instrumented,
        gc,
        types: program
            .types
            .iter()
            .map(|t| (t.name.text.as_str(), t))
            .collect(),
        literals: BTreeMap::new(),
        layouts: BTreeSet::new(),
        globals: PRELUDE.to_owned(),
    };
    if instrumented {
        module.globals.push_str("declare void @lite_report()\n");
    }
    let collect = if instrumented {
        "lite_gc_probe"
    } else {
        "lite_gc_collect"
    };
    if gc {
        module.globals.push_str(GC);
        writeln!(module.globals, "declare void @{collect}()").unwrap();
    }
    for t in &program.types {
        let fields = t.fields.iter().map(|f| llvm(&f.ty.ty)).collect::<Vec<_>>();
        writeln!(
            module.globals,
            "%T.{} = type {{ {} }}",
            t.name.text,
            fields.join(", ")
        )
        .unwrap();
    }
    let mut code = String::new();
    for f in &program.functions {
        if reachable.contains(&f.name.text) {
            code.push_str(&Emitter::function(&mut module, f, None, &f.name.text)?);
        }
    }
    for t in &program.types {
        for f in &t.methods {
            let key = format!("{}.{}", t.name.text, f.name.text);
            if reachable.contains(&key) {
                code.push_str(&Emitter::function(
                    &mut module,
                    f,
                    Some(&t.name.text),
                    &key,
                )?);
            }
        }
    }
    code.push_str("\ndefine i32 @main() {\nentry:\n  %result = call i32 @F.Main()\n");
    if gc {
        writeln!(code, "  call void @{collect}()").unwrap();
    }
    if instrumented {
        code.push_str("  call void @lite_report()\n");
    }
    code.push_str("  ret i32 %result\n}\n");
    module.globals.push_str(&code);
    Ok(module.globals)
}

struct Module<'a> {
    facts: &'a Facts,
    source: &'a str,
    line_starts: Vec<usize>,
    instrumented: bool,
    gc: bool,
    types: BTreeMap<&'a str, &'a TypeDecl>,
    literals: BTreeMap<String, String>,
    layouts: BTreeSet<String>,
    globals: String,
}

impl Module<'_> {
    fn literal(&mut self, value: &str) -> String {
        if let Some(id) = self.literals.get(value) {
            return id.clone();
        }
        let id = format!("@str.{}", self.literals.len());
        let len = value.len();
        write!(self.globals, "{id} = private constant {{ i64, i64, [{len} x i8] }} {{ i64 0, i64 {len}, [{len} x i8] c\"").unwrap();
        for b in value.bytes() {
            write!(self.globals, "\\{b:02X}").unwrap();
        }
        self.globals.push_str("\" }, align 8\n");
        self.literals.insert(value.to_owned(), id.clone());
        id
    }

    // Use the very same index paths for RC operations and GC finalization.
    fn paths(&self, name: &str, prefix: &str, strings: &mut Vec<String>, refs: &mut Vec<String>) {
        for (i, field) in self.types[name].fields.iter().enumerate() {
            let path = format!("{prefix}, i32 {i}");
            match &field.ty.ty {
                Ty::String => strings.push(path),
                Ty::Shared(..) => refs.push(path),
                Ty::Named(n) => self.paths(n, &path, strings, refs),
                _ => {}
            }
        }
    }

    fn layout(&mut self, name: &str) -> IrResult<()> {
        if !self.gc {
            return Err(format!("missing GC dependency for shared {name}"));
        }
        if self.layouts.insert(name.to_owned()) {
            let (mut strings, mut refs) = (vec![], vec![]);
            self.paths(name, "", &mut strings, &mut refs);
            // Let LLVM's target layout determine all padding, even for nested
            // aggregates with a mix of i1, i32 and pointer fields.
            let mut desc = format!(
                "@layout.{name} = private constant %Layout {{ i64 ptrtoint (ptr getelementptr (%T.{name}, ptr null, i64 1) to i64)"
            );
            for (kind, paths) in [("refs", refs), ("strings", strings)] {
                let n = paths.len();
                if n == 0 {
                    desc.push_str(", i64 0, ptr null");
                } else {
                    let offsets = paths.iter().map(|p| format!("i64 ptrtoint (ptr getelementptr (%T.{name}, ptr null, i32 0{p}) to i64)")).collect::<Vec<_>>();
                    writeln!(
                        self.globals,
                        "@{kind}.{name} = private constant [{n} x i64] [{}]",
                        offsets.join(", ")
                    )
                    .unwrap();
                    write!(desc, ", i64 {n}, ptr @{kind}.{name}").unwrap();
                }
            }
            writeln!(self.globals, "{desc} }}").unwrap();
        }
        Ok(())
    }
}

#[derive(Clone)]
struct Slot {
    ty: Ty,
    addr: String,
}

#[derive(Clone)]
enum Cleanup {
    Drop(Slot),
    Pop(String),
}

#[derive(Default)]
struct Frame {
    entry: String,
    body: String,
    next: usize,
    locals: Vec<(String, Slot)>,
    cleanups: Vec<Cleanup>,
}

struct Emitter<'m, 'a> {
    module: &'m mut Module<'a>,
    frame: Frame,
}

impl Emitter<'_, '_> {
    fn ty(&self, expr: &Expr) -> IrResult<Ty> {
        self.module
            .facts
            .types
            .get(&expr.span)
            .cloned()
            .ok_or_else(|| format!("missing type at byte {}", expr.span.start))
    }

    fn fresh(&mut self) -> String {
        let n = self.frame.next;
        self.frame.next += 1;
        format!("v{n}")
    }

    fn line(&mut self, text: impl std::fmt::Display) {
        writeln!(self.frame.body, "  {text}").unwrap();
    }

    fn label(&mut self, id: &str) {
        writeln!(self.frame.body, "{id}:").unwrap();
    }

    fn result(&mut self, op: String) -> String {
        let id = format!("%{}", self.fresh());
        self.line(format!("{id} = {op}"));
        id
    }

    fn alloca(&mut self, ty: &str) -> String {
        let id = format!("%{}", self.fresh());
        writeln!(self.frame.entry, "  {id} = alloca {ty}").unwrap();
        id
    }

    fn slot(&mut self, ty: Ty) -> Slot {
        let addr = if ty == Ty::Void {
            String::new()
        } else {
            self.alloca(&llvm(&ty))
        };
        Slot { ty, addr }
    }

    fn load(&mut self, s: &Slot) -> String {
        self.result(format!("load {}, ptr {}", llvm(&s.ty), s.addr))
    }

    fn store(&mut self, dst: &Slot, value: &str) {
        self.line(format!("store {} {value}, ptr {}", llvm(&dst.ty), dst.addr));
    }

    fn field(&mut self, base: &Slot, index: usize) -> Slot {
        let Ty::Named(name) = &base.ty else {
            unreachable!()
        };
        let ty = self.module.types[name.as_str()].fields[index].ty.ty.clone();
        let addr = self.result(format!(
            "getelementptr %T.{name}, ptr {}, i32 0, i32 {index}",
            base.addr
        ));
        Slot { ty, addr }
    }

    fn member(&mut self, base: &Slot, field: &Name) -> IrResult<Slot> {
        let Ty::Named(name) = &base.ty else {
            return Err(format!("invalid field on {}", base.ty));
        };
        let i = self.module.types[name.as_str()]
            .fields
            .iter()
            .position(|f| f.name.text == field.text)
            .ok_or_else(|| format!("missing field {name}.{}", field.text))?;
        Ok(self.field(base, i))
    }

    fn adjust(&mut self, slot: &Slot, op: &str) {
        match &slot.ty {
            Ty::Named(name) => {
                let mut paths = vec![];
                self.module.paths(name, "", &mut paths, &mut vec![]);
                for path in paths {
                    let addr = self.result(format!(
                        "getelementptr %T.{name}, ptr {}, i32 0{path}",
                        slot.addr
                    ));
                    let s = self.result(format!("load ptr, ptr {addr}"));
                    self.line(format!("call void @lite_{op}(ptr {s})"));
                }
            }
            Ty::String => {
                let s = self.load(slot);
                self.line(format!("call void @lite_{op}(ptr {s})"));
            }
            _ => {}
        }
    }

    fn drop_slot(&mut self, slot: &Slot) {
        if slot.ty == Ty::Builder {
            let b = self.load(slot);
            self.line(format!("call void @lite_drop(ptr {b})"));
        } else {
            self.adjust(slot, "release");
        }
    }

    fn own(&mut self, slot: &Slot) {
        let cleanup = match &slot.ty {
            Ty::Shared(..) => {
                let root = self.alloca("%Root");
                self.line(format!(
                    "call void @lite_gc_push(ptr {root}, ptr {})",
                    slot.addr
                ));
                Cleanup::Pop(root)
            }
            Ty::Builder | Ty::String | Ty::Named(_) => Cleanup::Drop(slot.clone()),
            _ => return,
        };
        self.frame.cleanups.push(cleanup);
    }

    fn unwind(&mut self, mark: usize) {
        while self.frame.cleanups.len() > mark {
            match self.frame.cleanups.pop().unwrap() {
                Cleanup::Drop(slot) => self.drop_slot(&slot),
                Cleanup::Pop(root) => self.line(format!("call void @lite_gc_pop(ptr {root})")),
            }
        }
    }
}
