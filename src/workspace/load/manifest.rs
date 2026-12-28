//! The deliberately small, line-oriented project format. All locations are
//! offsets into the original bytes, including a leading BOM and CRLF.
use super::*;

pub(super) struct Manifest {
    pub source: String,
    pub targets: BTreeMap<String, String>,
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

pub(super) fn parse(file: &str, bytes: &[u8]) -> Result<Manifest, String> {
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
    let mut project = false;
    let mut targets = false;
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
            let seen = match content {
                "[project]" => &mut project,
                "[targets]" => &mut targets,
                _ => return Err(fail("只允许 [project] 和 [targets]")),
            };
            if *seen {
                return Err(fail("清单表重复"));
            }
            *seen = true;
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
            _ => return Err(fail("键值对前需要表头")),
        }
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
    })
}
