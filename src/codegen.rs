//! LLVM text backend for checked LiteLang programs.
//!
//! Every owned value has a stack slot. Bindings and temporaries share a LIFO
//! cleanup stack. A child expression is cleaned up only after its parent has
//! taken a copy or received ownership. All slots live in the entry block.
use crate::ast::*;
use crate::facts::{Capture, Facts};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt::Write;

mod callbacks;
mod calls;
mod control;
mod debug;
mod eq;
mod expr;
mod layout;
mod lists;
mod stmt;
mod tables;
#[cfg(test)]
mod tests;

type IrResult<T> = Result<T, String>;

const PRELUDE: &str = r#"target triple = "x86_64-pc-windows-msvc"

declare void @lite_retain(ptr)
declare i32 @lite_next_identity()
declare void @lite_release(ptr)
declare ptr @lite_concat(ptr, ptr)
declare ptr @lite_int(i32)
declare ptr @lite_bool(i32)
declare i32 @lite_equal(ptr, ptr)
declare i32 @lite_bytes(ptr)
declare i32 @lite_runes(ptr)
%View = type { ptr, i64 }
%Callback = type { ptr, ptr }
declare void @lite_view(ptr, ptr)
declare void @lite_view_range(ptr, ptr, i32, i32, i32, i32)
declare ptr @lite_owned(ptr)
declare i32 @lite_view_equal(ptr, ptr)
declare i32 @lite_boundary(ptr, i32)
declare i32 @lite_byte_at(ptr, i32, i32, i32)
declare i32 @lite_char_at(ptr, i32, i32, i32)
declare i32 @lite_utf8_length(i32)
declare void @lite_append_char(ptr, i32)
declare ptr @lite_builder()
declare void @lite_append(ptr, ptr)
declare ptr @lite_finish(ptr)
declare void @lite_drop(ptr)
declare void @lite_panic(i32, i32, i32) noreturn
declare { i32, i1 } @llvm.sadd.with.overflow.i32(i32, i32)
declare { i32, i1 } @llvm.ssub.with.overflow.i32(i32, i32)
declare { i32, i1 } @llvm.smul.with.overflow.i32(i32, i32)
"#;

const IO: &str = r#"
declare void @lite_print(ptr)
declare i32 @lite_io_read_full(ptr, ptr)
declare i32 @lite_io_write(ptr, ptr)
declare i32 @lite_io_flush(ptr)
declare i32 @lite_io_error_line(ptr, ptr)
declare i32 @lite_io_end(i32)
"#;

const GC: &str = r#"
%Root = type { ptr, ptr }
%Layout = type { i64, i64, ptr, i64, ptr, ptr }
declare ptr @lite_gc_alloc(ptr)
declare void @lite_gc_push(ptr, ptr)
declare void @lite_gc_pop(ptr)
"#;

fn llvm(ty: &Ty) -> String {
    match ty {
        Ty::Void => "void".into(),
        Ty::Int | Ty::Char => "i32".into(),
        Ty::Byte => "i8".into(),
        Ty::View | Ty::ListView(_) => "%View".into(),
        Ty::Function(_) => "%Callback".into(),
        Ty::Bool => "i1".into(),
        Ty::Named(name) => format!("%T.{name}"),
        _ if ty.table().is_some() => "ptr".into(),
        Ty::String | Ty::Builder | Ty::Shared(..) | Ty::Null | Ty::List(_) | Ty::ListBuilder(_) => {
            "ptr".into()
        }
        Ty::Error | Ty::Param(_) | Ty::Generic(..) | Ty::Option(_) => {
            unreachable!("expected concrete type, got {ty}")
        }
    }
}

fn is_list(ty: &Ty) -> bool {
    matches!(ty, Ty::List(_) | Ty::ListBuilder(_) | Ty::ListView(_))
}

pub fn emit(
    program: &Program,
    facts: &Facts,
    reachable: &BTreeSet<String>,
    source: &str,
    instrumented: bool,
) -> Result<String, String> {
    let io = reachable
        .iter()
        .any(|key| facts.io.get(key).is_some_and(|streams| !streams.is_empty()));
    generate(
        program,
        facts,
        reachable,
        vec![Lines::new("main.lite", source)],
        instrumented,
        io,
        debug::Mode::Legacy,
    )
}

pub fn emit_project(
    program: &Program,
    facts: &Facts,
    reachable: &BTreeSet<String>,
    sources: &crate::project::Sources,
    instrumented: bool,
    io: bool,
) -> IrResult<String> {
    generate(
        program,
        facts,
        reachable,
        source_lines(sources),
        instrumented,
        io,
        debug::Mode::Legacy,
    )
}

/// New builds retain source sites even when no PDB is requested.
pub fn emit_project_with_lines(
    program: &Program,
    facts: &Facts,
    reachable: &BTreeSet<String>,
    sources: &crate::project::Sources,
    instrumented: bool,
    io: bool,
    lines: bool,
) -> IrResult<String> {
    generate(
        program,
        facts,
        reachable,
        source_lines(sources),
        instrumented,
        io,
        if lines {
            debug::Mode::Lines
        } else {
            debug::Mode::Sites
        },
    )
}

fn source_lines(sources: &crate::project::Sources) -> Vec<Lines<'_>> {
    sources
        .files
        .iter()
        .map(|file| Lines::new(&file.path, &file.text))
        .collect()
}

struct Lines<'a> {
    path: &'a str,
    source: &'a str,
    starts: Vec<usize>,
}

impl<'a> Lines<'a> {
    fn new(path: &'a str, source: &'a str) -> Self {
        Self {
            path,
            source,
            starts: std::iter::once(0)
                .chain(source.match_indices('\n').map(|(index, _)| index + 1))
                .collect(),
        }
    }
}

fn generate(
    program: &Program,
    facts: &Facts,
    reachable: &BTreeSet<String>,
    files: Vec<Lines<'_>>,
    instrumented: bool,
    io: bool,
    mode: debug::Mode,
) -> IrResult<String> {
    let gc = reachable
        .iter()
        .any(|key| facts.shared.get(key).is_some_and(|uses| !uses.is_empty()));
    let mut module = Module {
        debug: debug::Info::new(mode),
        facts,
        callbacks: facts
            .function_values
            .iter()
            .map(|(site, key)| {
                let captures = facts.captures.get(site).map_or(&[][..], Vec::as_slice);
                (key.as_str(), captures)
            })
            .collect(),
        files,
        enums: program
            .enums
            .iter()
            .map(|e| (e.name.text.as_str(), e))
            .collect(),
        functions: program
            .functions
            .iter()
            .map(|f| (f.name.text.clone(), f))
            .collect(),
        shapes: BTreeMap::new(),
        helpers: BTreeSet::new(),
        element_ops: BTreeSet::new(),
        comparisons: HashMap::new(),
        hashes: HashMap::new(),
        sites: BTreeSet::new(),
        site_files: BTreeSet::new(),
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
    if module.debug.has_sites() {
        module.globals.push_str(debug::DECLS);
    }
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
    module.define_layouts()?;
    for t in &program.types {
        for f in &t.methods {
            module
                .functions
                .insert(format!("{}.{}", t.name.text, f.name.text), f);
        }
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
        if !f.external && reachable.contains(&f.name.text) {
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
    module.emit_helpers();
    // An address-taken function can need stream symbols without ever being
    // invoked from Main. Only executed effects require finalizing streams.
    if io || code.contains("@lite_print(") || code.contains("@lite_io_") {
        module.globals.push_str(IO);
    }
    let mut main_args = Vec::new();
    if module.callbacks.contains_key("Main") {
        main_args.push("ptr null");
    }
    let wide_entry = module
        .functions
        .get("Main")
        .is_some_and(|f| !f.params.is_empty());
    // Keep the caller scope when LLVM inlines LiteLang Main into the CRT entry.
    let entry = if let Some(main) = module.functions.get("Main") {
        module.subprogram(
            if wide_entry { "wmain" } else { "main" },
            main.name.span,
            false,
        )?
    } else {
        None
    };
    let definition = entry.map_or_else(String::new, debug::Location::definition);
    if wide_entry {
        module
            .globals
            .push_str("declare ptr @lite_args(i32, ptr)\n");
        writeln!(
            code,
            "\ndefine i32 @wmain(i32 %argc, ptr %argv){definition} {{"
        )
        .unwrap();
        code.push_str(
            r#"entry:
  %slot = alloca ptr
  %args = call ptr @lite_args(i32 %argc, ptr %argv)
  store ptr %args, ptr %slot
"#,
        );
        main_args.push("ptr %slot");
    } else {
        writeln!(code, "\ndefine i32 @main(){definition} {{\nentry:").unwrap();
    }
    write!(
        code,
        "  %result = call i32 @F.Main({})",
        main_args.join(", ")
    )
    .unwrap();
    if let Some(location) = entry {
        location.append(&mut code);
    }
    code.push('\n');
    if wide_entry {
        code.push_str("  call void @lite_list_release(ptr %args)\n");
    }
    if module.globals.contains("@lite_list_") || code.contains("@lite_list_") {
        module.globals.push_str(lists::DECLS);
    }
    if module.globals.contains("@lite_table_") || code.contains("@lite_table_") {
        module.globals.push_str(tables::DECLS);
    }
    if code.contains("@lite_fs_")
        || code.contains("@lite_env_")
        || code.contains("@lite_process_")
        || module.globals.contains("@lite_fs_drop_")
    {
        module.globals.push_str(crate::platform::declarations());
    }
    if gc {
        writeln!(code, "  call void @{collect}()").unwrap();
    }
    if io {
        code.push_str("  %status = call i32 @lite_io_end(i32 %result)\n");
    }
    if instrumented {
        code.push_str("  call void @lite_report()\n");
    }
    // After constant folding this may be the only remaining instruction.
    code.push_str(if io {
        "  ret i32 %status"
    } else {
        "  ret i32 %result"
    });
    if let Some(location) = entry {
        location.append(&mut code);
    }
    code.push_str("\n}\n");
    module.globals.push_str(&code);
    module.debug.finish(&mut module.globals);
    Ok(module.globals)
}

struct Module<'a> {
    debug: debug::Info,
    facts: &'a Facts,
    // Concrete symbols, including separately specialized copies of one lambda.
    callbacks: BTreeMap<&'a str, &'a [Capture]>,
    files: Vec<Lines<'a>>,
    enums: BTreeMap<&'a str, &'a EnumDecl>,
    functions: BTreeMap<String, &'a Function>,
    shapes: BTreeMap<String, layout::Shape>,
    helpers: BTreeSet<(String, &'static str)>,
    element_ops: BTreeSet<&'static str>,
    pub(super) comparisons: HashMap<Ty, String>,
    pub(super) hashes: HashMap<Ty, String>,
    sites: BTreeSet<(FileId, usize)>,
    site_files: BTreeSet<FileId>,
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

    fn position(&self, span: Span) -> IrResult<(usize, usize)> {
        let file = self
            .files
            .get(span.file)
            .ok_or_else(|| format!("missing source {}", span.file))?;
        let line = file.starts.partition_point(|&offset| offset <= span.start);
        let prefix = file
            .source
            .get(file.starts[line - 1]..span.start)
            .ok_or_else(|| format!("invalid source offset {}", span.start))?;
        Ok((line, prefix.chars().count() + 1))
    }

    fn site(&mut self, span: Span) -> IrResult<String> {
        let id = format!("@site.{}.{}", span.file, span.start);
        if self.sites.insert((span.file, span.start)) {
            let (line, column) = self.position(span)?;
            let file = format!("@file.{}", span.file);
            if self.site_files.insert(span.file) {
                let path = self.files[span.file].path;
                write!(
                    self.globals,
                    "{file} = private constant [{} x i8] c\"",
                    path.len() + 1
                )
                .unwrap();
                for b in path.bytes() {
                    write!(self.globals, "\\{b:02X}").unwrap();
                }
                self.globals.push_str("\\00\"\n");
            }
            writeln!(self.globals, "{id} = private constant {{ ptr, i32, i32 }} {{ ptr {file}, i32 {line}, i32 {column} }}").unwrap();
        }
        Ok(id)
    }

    fn layout(&mut self, name: &str) -> IrResult<()> {
        if !self.gc {
            return Err(format!("missing GC dependency for shared {name}"));
        }
        if self.layouts.insert(name.to_owned()) {
            let (mut strings, mut refs) = (vec![], vec![]);
            let finalize = if self.shapes[name].dynamic {
                // One generated function releases *all* owned fields
                // of this object. The fixed string vector must remain empty.
                self.helpers.insert((name.into(), "release"));
                format!("@release.{name}")
            } else {
                self.string_paths(name, "", &mut strings);
                "null".into()
            };
            for (i, field) in self.types[name].fields.iter().enumerate() {
                if matches!(field.ty.ty, Ty::Shared(..)) {
                    refs.push(format!(", i32 {i}"));
                }
            }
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
            writeln!(self.globals, "{desc}, ptr {finalize} }}").unwrap();
        }
        Ok(())
    }
}

#[derive(Clone)]
struct Slot {
    ty: Ty,
    addr: String,
}

struct Local {
    name: Name,
    slot: Slot,
    // A foreach element and its projections are stable throughout the
    // loop body. Other locals may need snapshots before evaluating more code.
    element: bool,
}

#[derive(Clone)]
enum Cleanup {
    Drop(Slot),
    Pop(String),
}

#[derive(Default)]
struct Frame {
    location: Option<debug::Location>,
    entry: String,
    body: String,
    next: usize,
    locals: Vec<Local>,
    cleanups: Vec<Cleanup>,
    yields: Vec<YieldTarget>,
    loops: Vec<LoopTarget>,
}

#[derive(Clone)]
struct LoopTarget {
    next: String,
    done: String,
    mark: usize,
}

#[derive(Clone)]
struct YieldTarget {
    dst: Slot,
    done: String,
    mark: usize,
}

struct Emitter<'m, 'a> {
    module: &'m mut Module<'a>,
    frame: Frame,
    function: &'a Function,
}

impl Emitter<'_, '_> {
    fn local(&self, name: &Name) -> Option<&Local> {
        self.frame
            .locals
            .iter()
            .rev()
            .find(|local| local.name.text == name.text)
    }

    fn borrows_element(&self, mut expr: &Expr) -> bool {
        while let ExprKind::Member(base, _) = &expr.kind {
            expr = base;
        }
        matches!(&expr.kind, ExprKind::Name(n) if self.local(n).is_some_and(|local| local.element))
    }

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
        write!(self.frame.body, "  {text}").unwrap();
        if let Some(location) = self.frame.location {
            location.append(&mut self.frame.body);
        }
        self.frame.body.push('\n');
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

    fn adjust(&mut self, slot: &Slot, op: &'static str) {
        match &slot.ty {
            Ty::Named(name) if self.module.shapes[name].needs_drop => {
                debug_assert!(
                    op == "release"
                        || !self
                            .module
                            .types
                            .get(name.as_str())
                            .is_some_and(|t| t.unique)
                );
                self.module.helpers.insert((name.clone(), op));
                self.line(format!("call void @{op}.{name}(ptr {})", slot.addr));
            }
            Ty::String | Ty::List(_) | Ty::ListBuilder(_) | Ty::Builder | Ty::Generic(..) => {
                let s = self.load(slot);
                let callee = layout::pointer_op(&slot.ty, op);
                self.line(format!("call void @{callee}(ptr {s})"));
            }
            _ => {}
        }
    }

    fn drop_slot(&mut self, slot: &Slot) {
        self.adjust(slot, "release");
    }

    fn own(&mut self, slot: &Slot) {
        let cleanup = match &slot.ty {
            // An annotated nullable handle may only ever hold null. Without
            // any reachable shared allocation there is no collector to root it in.
            Ty::Shared(..) if !self.module.gc => return,
            Ty::Shared(..) => {
                let root = self.alloca("%Root");
                self.line(format!(
                    "call void @lite_gc_push(ptr {root}, ptr {})",
                    slot.addr
                ));
                Cleanup::Pop(root)
            }
            Ty::Named(name) if !self.module.shapes[name].needs_drop => return,
            Ty::Builder
            | Ty::String
            | Ty::Named(_)
            | Ty::List(_)
            | Ty::ListBuilder(_)
            | Ty::Generic(..) => Cleanup::Drop(slot.clone()),
            _ => return,
        };
        self.frame.cleanups.push(cleanup);
    }

    fn unwind(&mut self, mark: usize) {
        self.emit_cleanup(mark);
        self.frame.cleanups.truncate(mark);
    }

    // A branch exit leaves the compile-time stack intact for sibling paths.
    fn emit_cleanup(&mut self, mark: usize) {
        for i in (mark..self.frame.cleanups.len()).rev() {
            match self.frame.cleanups[i].clone() {
                Cleanup::Drop(slot) => self.drop_slot(&slot),
                Cleanup::Pop(root) => self.line(format!("call void @lite_gc_pop(ptr {root})")),
            }
        }
    }
}
