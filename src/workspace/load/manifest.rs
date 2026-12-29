//! The deliberately small, line-oriented project format. All locations are
//! offsets into the original bytes, including a leading BOM and CRLF.
use super::*;

mod config;
pub use config::{BuildConfig, BuildOptions};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Manifest {
    pub source: String,
    pub targets: BTreeMap<String, String>,
    pub build: BuildOptions,
}

pub(super) fn segment(s: &str) -> bool {
    s.as_bytes().first().is_some_and(u8::is_ascii_lowercase)
        && s.bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'_')
}

pub(super) fn user_module(s: &str) -> bool {
    s != "std" && !s.starts_with("std.") && s.split('.').all(segment)
}

impl Snapshot {
    /// Resolve against the frozen manifest bytes, even if the file has changed.
    pub fn build_options(&self) -> Result<BuildOptions, String> {
        match &self.manifest {
            Some(bytes) => Ok(parse(&self.request.entry, bytes)?.build),
            None => Ok(BuildOptions::default()),
        }
    }

    /// Preserve a manifest location across the CLI's String tool-error boundary.
    pub fn manifest_location(message: &str) -> Option<serde_json::Value> {
        let (range, rest) = message.strip_prefix("清单[")?.split_once("] ")?;
        let (lo, hi) = range.split_once("..")?;
        let file = rest.split_once(": ")?.0;
        Some(serde_json::json!({
            "file":file, "start":lo.parse::<usize>().ok()?, "end":hi.parse::<usize>().ok()?
        }))
    }
}

/// Parse the entire manifest without opening files or selecting a target.
pub fn parse(file: &str, bytes: &[u8]) -> Result<Manifest, String> {
    let error =
        |start: usize, end: usize, message: &str| format!("清单[{start}..{end}] {file}: {message}");
    let text = std::str::from_utf8(bytes).map_err(|e| {
        let start = e.valid_up_to();
        error(
            start,
            e.error_len().map_or(bytes.len(), |n| start + n),
            "无效的 UTF-8 字节",
        )
    })?;
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut offset = bytes.len() - text.len();
    let mut tables = std::collections::BTreeSet::new();
    let mut build = BuildOptions::default();
    let mut empty_config = None;
    let empty_table = |(lo, hi)| error(lo, hi, "构建配置表至少需要一个字段");
    let mut section = "";
    let mut name = None;
    let mut source = None;
    let mut entries = BTreeMap::new();
    for raw in text.split_inclusive('\n') {
        let line = raw
            .strip_suffix("\r\n")
            .or_else(|| raw.strip_suffix('\n'))
            .unwrap_or(raw);
        let start = offset;
        offset += raw.len();
        let fail = |message: &str| error(start, start + line.len(), message);
        if line.chars().any(|ch| ch.is_ascii_control() && ch != '\t') {
            return Err(fail("仅支持 LF 或 CRLF 换行，不接受控制字符"));
        }
        let content = line.split('#').next().unwrap().trim_matches([' ', '\t']);
        if content.is_empty() {
            continue;
        }
        if content.starts_with('[') {
            if let Some(span) = empty_config {
                return Err(empty_table(span));
            }
            if !tables.insert(content) {
                return Err(fail("清单表重复"));
            }
            match content {
                "[project]" | "[targets]" => {}
                "[build]" | "[profile.dev]" | "[profile.release]" => {
                    empty_config = Some((start, start + line.len()));
                }
                _ => return Err(fail("未知的清单表")),
            }
            section = content;
            continue;
        }
        let (key, value) = content.split_once('=').ok_or_else(|| fail("需要键值对"))?;
        let key = key.trim_end_matches([' ', '\t']);
        let value = value
            .trim_start_matches([' ', '\t'])
            .strip_prefix('"')
            .and_then(|v| v.strip_suffix('"'))
            .ok_or_else(|| fail("需要无转义的双引号字符串"))?;
        match section {
            "[project]" => match key {
                "name" if name.is_none() && segment(value) => name = Some(value),
                "source" if source.is_none() && value.split('/').all(segment) => {
                    source = Some(value)
                }
                _ => return Err(fail("项目字段未知、重复或值无效")),
            },
            "[targets]" => {
                if !segment(key) || !user_module(value) {
                    return Err(fail("目标名或入口模块无效"));
                }
                if entries.insert(key.to_owned(), value.to_owned()).is_some() {
                    return Err(fail("目标名重复"));
                }
            }
            "[build]" | "[profile.dev]" | "[profile.release]" => {
                build.insert(section, key, value).map_err(fail)?;
                empty_config = None;
            }
            _ => return Err(fail("键值对前需要表头")),
        }
    }
    if let Some(span) = empty_config {
        return Err(empty_table(span));
    }
    let missing = |message: &str| error(bytes.len(), bytes.len(), message);
    if name.is_none() {
        return Err(missing("缺少 project.name"));
    }
    let source = source.ok_or_else(|| missing("缺少 project.source"))?;
    if entries.is_empty() {
        return Err(missing("[targets] 至少需要一个目标"));
    }
    Ok(Manifest {
        source: source.to_owned(),
        targets: entries,
        build,
    })
}
