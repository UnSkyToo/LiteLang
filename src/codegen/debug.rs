//! CodeView line tables are optional. Checked operations in a new build
//! always carry their own LiteSite, even after inlining or stripping.
use super::*;

pub(super) const DECLS: &str = r#"
declare void @lite_panic_site(ptr, i32) noreturn
declare i32 @lite_byte_at_site(ptr, i32, ptr)
declare i32 @lite_char_at_site(ptr, i32, ptr)
declare void @lite_view_range_site(ptr, ptr, i32, i32, ptr)
"#;

pub(super) enum Mode {
    Legacy,
    Sites,
    Lines,
}

pub(super) struct Info {
    mode: Mode,
    files: BTreeMap<FileId, usize>,
    nodes: Vec<String>,
}

#[derive(Clone, Copy)]
pub(super) struct Location {
    scope: usize,
    line: usize,
    bytes: usize,
}

impl Location {
    pub(super) fn definition(self) -> String {
        format!(" !dbg !{}", self.scope)
    }

    pub(super) fn append(self, body: &mut String) {
        write!(body, ", !dbg !{}, !lite.span !{}", self.line, self.bytes).unwrap();
    }
}

fn quoted(s: &str) -> String {
    let mut text = String::new();
    for b in s.bytes() {
        match b {
            b' '..=b'~' if !matches!(b, b'"' | b'\\') => text.push(b as char),
            _ => write!(text, "\\{b:02X}").unwrap(),
        }
    }
    text
}

impl Info {
    pub(super) fn new(mode: Mode) -> Self {
        Self {
            mode,
            files: BTreeMap::new(),
            nodes: Vec::new(),
        }
    }

    pub(super) fn has_sites(&self) -> bool {
        !matches!(self.mode, Mode::Legacy)
    }

    fn node(&mut self, data: String) -> usize {
        // Reserve 0..=4 for the module flags, CU and shared subroutine type.
        let index = self.nodes.len() + 5;
        self.nodes.push(data);
        index
    }

    fn file(&mut self, id: FileId, file: &Lines<'_>) -> IrResult<usize> {
        if let Some(&index) = self.files.get(&id) {
            return Ok(index);
        }
        let path = quoted(file.path);
        let hash = crate::fingerprint(file.source.as_bytes())?;
        let checksum = hash
            .strip_prefix("sha256:")
            .map_or_else(String::new, |digest| {
                format!(r#", checksumkind: CSK_SHA256, checksum: "{digest}""#)
            });
        let index = self.node(format!(
            r#"!DIFile(filename: "{path}", directory: "."{checksum})"#
        ));
        self.files.insert(id, index);
        Ok(index)
    }

    pub(super) fn finish(self, output: &mut String) {
        if self.nodes.is_empty() {
            return;
        }
        // CodeView has no LiteLang language ID. Use C99 for the calling
        // convention and explicitly identify the producer. No variable info.
        output.push_str(r#"
!llvm.module.flags = !{!0, !1}
!llvm.dbg.cu = !{!2}
!0 = !{i32 2, !"CodeView", i32 1}
!1 = !{i32 2, !"Debug Info Version", i32 3}
!2 = distinct !DICompileUnit(language: DW_LANG_C99, file: !5, producer: "LiteLang", isOptimized: false, runtimeVersion: 0, emissionKind: LineTablesOnly)
!3 = !DISubroutineType(types: !4)
!4 = !{}
"#);
        for (i, node) in self.nodes.iter().enumerate() {
            writeln!(output, "!{} = {node}", i + 5).unwrap();
        }
    }
}

impl Module<'_> {
    fn location(&mut self, span: Span, scope: usize) -> IrResult<Location> {
        let (line, column) = self.position(span)?;
        // LLVM encodes columns in 16 bits. Zero means unknown. Never truncate
        // into a different column. The runtime site still has the full value.
        let column = u16::try_from(column).unwrap_or(0);
        let line = self.debug.node(format!(
            "!DILocation(line: {line}, column: {column}, scope: !{scope})"
        ));
        let bytes = self
            .debug
            .node(format!("!{{i64 {}, i64 {}}}", span.start, span.end));
        Ok(Location { scope, line, bytes })
    }

    pub(super) fn subprogram(
        &mut self,
        name: &str,
        span: Span,
        internal: bool,
    ) -> IrResult<Option<Location>> {
        if !matches!(self.debug.mode, Mode::Lines) {
            return Ok(None);
        }
        let (line, _) = self.position(span)?;
        let file = self.debug.file(span.file, &self.files[span.file])?;
        let name = quoted(name);
        let flags = if internal {
            "DISPFlagLocalToUnit | DISPFlagDefinition"
        } else {
            "DISPFlagDefinition"
        };
        let scope = self.debug.node(format!(
            r#"distinct !DISubprogram(name: "{name}", linkageName: "{name}", scope: !{file}, file: !{file}, line: {line}, type: !3, scopeLine: {line}, spFlags: {flags}, unit: !2)"#
        ));
        self.location(span, scope).map(Some)
    }
}

impl Emitter<'_, '_> {
    pub(super) fn begin_function(&mut self, key: &str) -> IrResult<String> {
        self.frame.location =
            self.module
                .subprogram(&format!("F.{key}"), self.function.name.span, true)?;
        Ok(self
            .frame
            .location
            .map_or_else(String::new, Location::definition))
    }

    pub(super) fn locate(&mut self, span: Span) -> IrResult<()> {
        if let Some(parent) = self.frame.location {
            if span.file != self.function.name.span.file {
                return Err(format!(
                    "source file mismatch in {}",
                    self.function.name.text
                ));
            }
            self.frame.location = Some(self.module.location(span, parent.scope)?);
        }
        Ok(())
    }

    pub(super) fn text_read(
        &mut self,
        method: &str,
        view: &str,
        index: &str,
        span: Span,
    ) -> IrResult<String> {
        let op = if method == "ByteAt" {
            "byte_at"
        } else {
            "char_at"
        };
        let call = if self.module.debug.has_sites() {
            let site = self.module.site(span)?;
            format!("call i32 @lite_{op}_site(ptr {view}, i32 {index}, ptr {site})")
        } else {
            let (line, col) = self.module.position(span)?;
            format!("call i32 @lite_{op}(ptr {view}, i32 {index}, i32 {line}, i32 {col})")
        };
        Ok(self.result(call))
    }

    pub(super) fn text_range(
        &mut self,
        addr: &str,
        s: &str,
        start: &str,
        end: &str,
        span: Span,
    ) -> IrResult<()> {
        if self.module.debug.has_sites() {
            let site = self.module.site(span)?;
            self.line(format!("call void @lite_view_range_site(ptr {addr}, ptr {s}, i32 {start}, i32 {end}, ptr {site})"));
        } else {
            let (line, col) = self.module.position(span)?;
            self.line(format!("call void @lite_view_range(ptr {addr}, ptr {s}, i32 {start}, i32 {end}, i32 {line}, i32 {col})"));
        }
        Ok(())
    }
}
