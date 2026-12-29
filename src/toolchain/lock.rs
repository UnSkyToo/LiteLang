use super::*;
use std::io::{Read, Write};

pub(super) const FILE: &str = "lite.toolchain.lock";
const LIMIT: u64 = 64 * 1024;

pub(super) fn header() -> Entries {
    [
        ("format", "1"),
        ("abi", ABI),
        ("platform", "windows-x64"),
        ("cpu", "x86-64"),
        (
            "profiles",
            "legacy:none:2,fast-build:none:0,speed:O2:2,size:Oz:2",
        ),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_owned(), v.to_owned()))
    .collect()
}

// Shared, bounded reader for the lock and the tool setup manifests.
pub(super) fn read(path: &Path) -> Result<Entries, String> {
    let mut text = String::new();
    fs::File::open(path)
        .and_then(|f| f.take(LIMIT + 1).read_to_string(&mut text))
        .map_err(|e| format!("无法读取 {}，{e}", path.display()))?;
    if text.len() > LIMIT as usize
        || text.bytes().any(|b| b < 32 && b != b'\n')
        || text.starts_with('\u{feff}')
        || !text.ends_with('\n')
    {
        return Err(format!(
            "{} 应为不超过 {LIMIT} 字节的 UTF-8 LF 文本",
            path.display()
        ));
    }
    let mut map = Entries::new();
    for (index, line) in text.lines().enumerate() {
        let error = || format!("{} 第 {} 行格式错误或键重复", path.display(), index + 1);
        let (key, value) = line.split_once('=').ok_or_else(error)?;
        if key.is_empty() || value.is_empty() || map.insert(key.into(), value.into()).is_some() {
            return Err(error());
        }
    }
    Ok(map)
}

fn digest_key(key: &str) -> bool {
    if let Some(name) = key.strip_prefix("lib.") {
        return LIBRARIES.contains(&name);
    }
    if let Some(dep) = key.strip_prefix("dep.") {
        return dep.split_once('.').is_some_and(|(tool, name)| {
            matches!(tool, "opt" | "llc" | "link")
                && !name.starts_with('.')
                && (name.ends_with(".dll") || name.ends_with(".exe"))
                && name
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"._-".contains(&b))
        });
    }
    matches!(key, "seed" | "native" | "opt" | "llc" | "link" | "std") || RUNTIMES.contains(&key)
}

pub(super) fn verify(root: &Path, expected: &Entries) -> Result<(), String> {
    let path = root.join(FILE);
    let actual = read(&path)?;
    for (key, value) in &actual {
        if matches!(
            key.as_str(),
            "format" | "abi" | "cpu" | "platform" | "profiles"
        ) {
            continue;
        }
        if key == "linker" && matches!(value.as_str(), "msvc" | "lld") {
            continue;
        }
        if !digest_key(key)
            || value.len() != 64
            || !value
                .bytes()
                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
        {
            return Err(format!("{FILE} 未知项或非规范摘要 {key}"));
        }
        if let Some(dep) = key.strip_prefix("dep.")
            && dep
                .split_once('.')
                .is_some_and(|(tool, _)| expected.contains_key(tool))
            && !expected.contains_key(key)
        {
            return Err(format!("{FILE} 所需工具依赖无法确认 {key}"));
        }
    }
    for (key, value) in expected {
        match actual.get(key) {
            None => return Err(format!("{FILE} 缺少 {key}")),
            Some(old) if old != value => {
                return Err(format!("{FILE} 不匹配 {key}，锁定 {old}，实际 {value}"));
            }
            _ => {}
        }
    }
    Ok(())
}

pub(super) fn encode(entries: &Entries) -> String {
    entries.iter().map(|(k, v)| format!("{k}={v}\n")).collect()
}

// Avoid following an output link or truncating a previous lock on a short
// write. Both names are in the selected source directory.
pub(super) fn publish(root: &Path, text: &str) -> Result<(), String> {
    let path = root.join(FILE);
    match path.symlink_metadata() {
        Ok(info) if !info.is_file() => return Err(format!("{FILE} 必须是普通文件")),
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(format!("{FILE}，{e}")),
        _ => {}
    }
    let temp = root.join(format!(".{FILE}.{}.tmp", std::process::id()));
    let mut file = fs::File::create_new(&temp).map_err(|e| format!("无法暂存 {FILE}，{e}"))?;
    let written = file
        .write_all(text.as_bytes())
        .and_then(|_| file.sync_all());
    drop(file);
    if let Err(e) = written.and_then(|_| fs::rename(&temp, &path)) {
        let cleanup = fs::remove_file(&temp).err();
        return Err(format!("无法发布 {FILE}，{e}，暂存清理错误 {cleanup:?}"));
    }
    Ok(())
}
