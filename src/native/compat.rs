//! Adapter for the fixed paths used by v1 clients and standalone relink tests.
use super::{Options, link_with, object, read, write};
use crate::toolchain;
use serde_json::{Value, json};
use std::fs::{self, File, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

#[allow(dead_code)]
pub fn build(
    path: &Path,
    ir: &str,
    gc: bool,
    probe: bool,
    io: bool,
    lists: bool,
) -> Result<PathBuf, String> {
    build_with_instances(path, ir, gc, probe, io, lists, "")
}

pub fn build_with_instances(
    path: &Path,
    ir: &str,
    gc: bool,
    probe: bool,
    _io: bool,
    _lists: bool,
    instances: &str,
) -> Result<PathBuf, String> {
    let stem = path
        .file_stem()
        .filter(|s| *s != "." && *s != "..")
        .ok_or("源文件名无效")?;
    let output = path.with_extension("exe");
    let dir = path.parent().unwrap().join(".lite").join(stem);
    build_in(&dir, &output, ir, gc, probe, instances)?;
    Ok(output)
}

#[allow(dead_code)]
pub fn build_target(
    dir: &Path,
    name: &str,
    ir: &str,
    gc: bool,
    probe: bool,
    io: bool,
) -> Result<PathBuf, String> {
    build_target_with_instances(dir, name, ir, gc, probe, io, "")
}

pub fn build_target_with_instances(
    dir: &Path,
    name: &str,
    ir: &str,
    gc: bool,
    probe: bool,
    _io: bool,
    instances: &str,
) -> Result<PathBuf, String> {
    if !name.starts_with(|c: char| c.is_ascii_lowercase())
        || !name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
    {
        return Err("无效的构建目标名".into());
    }
    let output = dir.join(format!("{name}.exe"));
    build_in(dir, &output, ir, gc, probe, instances)?;
    Ok(output)
}

const MEMBERS: &[&str] = &[
    "core.obj",
    "io.obj",
    "list.obj",
    "table.obj",
    "fs.obj",
    "args.obj",
    "gc.obj",
];

// The kit archives use short leaf names. Extract only literal names from our
// allowlist. Never use an archive-controlled name as a filesystem path.
fn extract<'a>(archive: &'a [u8], wanted: &str) -> Option<&'a [u8]> {
    let mut rest = archive.strip_prefix(b"!<arch>\n")?;
    while !rest.is_empty() {
        let header = rest.get(..60)?;
        if &header[58..] != b"\x60\n" {
            return None;
        }
        let name = std::str::from_utf8(&header[..16])
            .ok()?
            .trim_end()
            .trim_end_matches('/');
        let size = std::str::from_utf8(&header[48..58])
            .ok()?
            .trim()
            .parse::<usize>()
            .ok()?;
        let data = rest.get(60..)?.get(..size)?;
        if name == wanted {
            return data.starts_with(&[0x64, 0x86]).then_some(data);
        }
        rest = rest.get(60 + size + size % 2..)?;
    }
    None
}

fn members(
    dir: &Path,
    tools: &toolchain::Toolchain,
    coff: &Value,
    gc: bool,
) -> Result<Vec<&'static str>, String> {
    let symbols = coff["runtime_symbols"]
        .as_array()
        .ok_or("COFF 无运行库证据")?;
    let uses = |prefix: &str| {
        symbols
            .iter()
            .any(|s| s.as_str().is_some_and(|n| n.starts_with(prefix)))
    };
    let files = uses("lite_fs_");
    let args = uses("lite_args");
    let selected = [
        true,
        uses("lite_io_") || uses("lite_print"),
        files || args || uses("lite_list_"),
        uses("lite_table_") || uses("lite_hash_string"),
        files,
        args,
        gc,
    ];
    let rt = read(&tools.runtime)?;
    let tracing = if gc {
        read(&tools.gc_runtime)?
    } else {
        Vec::new()
    };
    let mut names = Vec::new();
    for (&name, include) in MEMBERS.iter().zip(selected) {
        if include {
            let archive = if name == "gc.obj" { &tracing } else { &rt };
            let bytes =
                extract(archive, name).ok_or_else(|| format!("预编译运行库缺少有效成员 {name}"))?;
            write(&dir.join(name), bytes)?;
            names.push(name);
        }
    }
    Ok(names)
}

fn pin(path: &Path, create: bool) -> io::Result<File> {
    if create
        && let Err(e) = fs::create_dir(path)
        && e.kind() != io::ErrorKind::AlreadyExists
    {
        return Err(e);
    }
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // BACKUP_SEMANTICS | OPEN_REPARSE_POINT, no FILE_SHARE_DELETE.
        options.custom_flags(0x0220_0000).share_mode(3);
    }
    let file = options.open(path)?;
    #[cfg(windows)]
    check_handle(&file)?;
    if !file.metadata()?.is_dir() || path.canonicalize()? != path {
        return Err(io::Error::other("拒绝链接或别名目录"));
    }
    Ok(file)
}

#[cfg(windows)]
fn check_handle(file: &File) -> io::Result<()> {
    use std::os::windows::fs::MetadataExt;
    use std::os::windows::io::AsRawHandle;
    let metadata = file.metadata()?;
    if metadata.file_attributes() & 0x400 != 0 {
        return Err(io::Error::other("拒绝重解析点"));
    }
    if metadata.is_dir() {
        return Ok(());
    }
    // FILE_STANDARD_INFO. MetadataExt::number_of_links is unstable.
    #[repr(C)]
    #[derive(Default)]
    struct Info {
        allocation: i64,
        end: i64,
        links: u32,
        delete_pending: u8,
        directory: u8,
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetFileInformationByHandleEx(
            file: *mut std::ffi::c_void,
            class: u32,
            info: *mut Info,
            size: u32,
        ) -> i32;
    }
    let mut info = Info::default();
    // SAFETY: the handle is borrowed for this call and info has the Win32 layout.
    if unsafe {
        GetFileInformationByHandleEx(file.as_raw_handle(), 1, &mut info, size_of::<Info>() as u32)
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    if info.links != 1 || info.delete_pending != 0 {
        return Err(io::Error::other("拒绝硬链接或待删除文件"));
    }
    Ok(())
}

fn lock(dir: &Path) -> io::Result<File> {
    let path = dir.join("native.lock");
    let mut options = OpenOptions::new();
    options.read(true).write(true).create(true).truncate(false);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.custom_flags(0x0020_0000).share_mode(3);
    }
    let file = options.open(&path)?;
    #[cfg(windows)]
    check_handle(&file)?;
    if !file.metadata()?.is_file() || path.canonicalize()? != path {
        return Err(io::Error::other("无效锁文件"));
    }
    file.try_lock()?;
    Ok(file)
}

fn replaceable(path: &Path) -> io::Result<bool> {
    match path.symlink_metadata() {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e),
        Ok(m) if m.is_file() && !m.permissions().readonly() && path.canonicalize()? == path => {
            #[cfg(windows)]
            {
                use std::os::windows::fs::OpenOptionsExt;
                check_handle(
                    &OpenOptions::new()
                        .read(true)
                        .custom_flags(0x0020_0000)
                        .open(path)?,
                )?;
            }
            Ok(true)
        }
        Ok(_) => Err(io::Error::other("拒绝替换目录、链接、别名或只读文件")),
    }
}

// A legacy client observes the executable directly. Switch it once, last,
// and restore every displaced sidecar if any preceding operation fails.
fn publish(
    stage: &Path,
    dir: &Path,
    exe: &Path,
    names: &[&str],
    selected: &[&str],
) -> Result<(), String> {
    let mut undo = Vec::new();
    let mut current = exe.to_owned();
    let result = (|| -> io::Result<()> {
        replaceable(exe)?;
        for &name in names {
            current = dir.join(name);
            let backup = if replaceable(&current)? {
                let old = stage.join(format!("old-{name}"));
                fs::rename(&current, &old)?;
                Some(old)
            } else {
                None
            };
            undo.push((current.clone(), backup, false));
            if !MEMBERS.contains(&name) || selected.contains(&name) {
                fs::rename(stage.join(name), &current)?;
                undo.last_mut().unwrap().2 = true;
            }
        }
        current = exe.to_owned();
        fs::rename(stage.join("program.exe"), exe)
    })();
    if let Err(e) = result {
        let mut message = format!("未发布，无法更新 {}，{e}", current.display());
        for (dest, old, installed) in undo.into_iter().rev() {
            let restored = match old {
                Some(old) => fs::rename(old, &dest),
                None if installed => fs::remove_file(&dest),
                _ => Ok(()),
            };
            if let Err(e) = restored {
                message.push_str(&format!("，需复核 {}，{e}", dest.display()));
            }
        }
        return Err(message);
    }
    for (_, old, _) in undo {
        if let Some(path) = old
            && let Err(e) = fs::remove_file(&path)
        {
            eprintln!("已发布，清理 {} 失败，{e}", path.display());
        }
    }
    Ok(())
}

fn build_in(
    dir: &Path,
    output: &Path,
    ir: &str,
    gc: bool,
    probe: bool,
    instances: &str,
) -> Result<(), String> {
    let tools = toolchain::resolve("msvc", "exe", gc, probe)?;
    let opts = Options {
        gc,
        probe,
        ..Options::default()
    };
    let absolute = std::path::absolute(dir).map_err(|e| e.to_string())?;
    let parent = absolute.parent().ok_or("输出目录无效")?;
    let root = parent
        .parent()
        .ok_or("输出根无效")?
        .canonicalize()
        .map_err(|e| e.to_string())?;
    let parent = root.join(parent.file_name().ok_or("无效父目录")?);
    let dir = parent.join(absolute.file_name().ok_or("无效目录")?);
    let fail = |e| format!("无法保护构建目录 {}，{e}", dir.display());
    let _root = pin(&root, false).map_err(fail)?;
    let _parent = pin(&parent, true).map_err(fail)?;
    let _dir = pin(&dir, true).map_err(fail)?;
    let _lock = lock(&dir).map_err(|e| format!("无法独占 {}，{e}", dir.display()))?;
    let exe = std::path::absolute(output).map_err(fail)?;
    let exe = exe
        .parent()
        .ok_or("无效路径")?
        .canonicalize()
        .map_err(fail)?
        .join(exe.file_name().ok_or("无效输出名")?);
    let time = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let stage = dir.join(format!(".native-{}-{time}", std::process::id()));
    fs::create_dir(&stage).map_err(fail)?;
    let guard = pin(&stage, false).map_err(fail)?;
    let run = || -> Result<(), String> {
        let obj = object(&stage, ir, &tools, &opts)?;
        let selected = members(&stage, &tools, &obj["coff"], gc)?;
        let link = link_with(&stage, &tools, &opts, &selected)?;
        let mut evidence = json!({"object":obj,"link":link,"tools":tools.report(),"sha256":{}});
        let mut names = vec!["program.ll", "verified.ll", "program.obj", "program.map"];
        if !instances.is_empty() {
            let path = stage.join("instances.json");
            write(&path, instances.as_bytes())?;
            if read(&path)? != instances.as_bytes() {
                return Err("实例清单写入不完整".into());
            }
            names.push("instances.json");
        }
        for name in names.iter().chain(&selected).chain([&"program.exe"]) {
            evidence["sha256"][*name] = json!(toolchain::sha256(&read(&stage.join(name))?)?);
        }
        write(&stage.join("native.json"), evidence.to_string().as_bytes())?;
        names.push("native.json");
        names.extend_from_slice(MEMBERS);
        tools.recheck()?;
        publish(&stage, &dir, &exe, &names, &selected)
    };
    run().map_err(|e| format!("{e}，保留暂存 {}", stage.display()))?;
    drop(guard);
    if let Err(e) = fs::remove_dir(&stage) {
        eprintln!("已发布，保留 {}，{e}", stage.display());
    }
    Ok(())
}
