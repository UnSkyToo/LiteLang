//! Filesystem discovery only. Do not call VS locators which can run vswhere
//! or cl.exe, even when the caller only requested a plan.
use super::*;

fn explicit(key: &str) -> Result<Option<PathBuf>, String> {
    let Some(value) = env::var_os(key) else {
        return Ok(None);
    };
    let path = PathBuf::from(value);
    if !path.is_absolute() || path.to_str().is_none() {
        return Err(format!("{key} 须为非空绝对路径"));
    }
    Ok(Some(path))
}

pub(super) fn executable(bytes: &[u8]) -> bool {
    pe(bytes, false)
}

fn pe(bytes: &[u8], dll: bool) -> bool {
    if !bytes.starts_with(b"MZ") || bytes.len() < 64 {
        return false;
    }
    let start = u32::from_le_bytes(bytes[60..64].try_into().unwrap()) as usize;
    let Some(header) = bytes.get(start..).and_then(|data| data.get(..26)) else {
        return false;
    };
    header.starts_with(b"PE\0\0\x64\x86")
        && header[22] & 2 != 0
        && (header[23] & 0x20 != 0) == dll
        && header[24..] == [11, 2]
}

// COFF archives also contain index members, architecture-neutral aliases,
// short import headers and occasionally bigobj headers.
fn archive(bytes: &[u8]) -> bool {
    let Some(mut rest) = bytes.strip_prefix(b"!<arch>\n") else {
        return false;
    };
    let mut found = false;
    while !rest.is_empty() {
        let Some(header) = rest.get(..60) else {
            return false;
        };
        let Some(len) = std::str::from_utf8(&header[48..58])
            .ok()
            .and_then(|s| s.trim().parse::<usize>().ok())
        else {
            return false;
        };
        if header[58..] != [96, 10] || len > rest.len() - 60 {
            return false;
        }
        let data = &rest[60..60 + len];
        let Some(next) = rest.get(60 + len + len % 2..) else {
            return false;
        };
        rest = next;
        if header.starts_with(b"/ ") || header.starts_with(b"// ") {
            continue;
        }
        if data.len() < 20 {
            return false;
        }
        let machine = if data.starts_with(&[0, 0, 255, 255]) {
            &data[6..8]
        } else {
            &data[..2]
        };
        if machine != [0, 0] && machine != [0x64, 0x86] {
            return false;
        }
        found = true;
    }
    found
}

pub(super) struct Kit {
    root: PathBuf,
    source: &'static str,
}

impl Kit {
    pub(super) fn new(seed: &Path) -> Result<Self, String> {
        if let Some(root) = explicit("LITE_TOOLCHAIN")? {
            return Ok(Self {
                root,
                source: "LITE_TOOLCHAIN",
            });
        }
        let dir = seed.parent().ok_or("无法定位工具目录")?;
        let local = dir.join("toolchain");
        if local.try_exists().map_err(|e| e.to_string())? {
            return Ok(Self {
                root: local,
                source: "bundled",
            });
        }
        if matches!(
            dir.file_name().and_then(|n| n.to_str()),
            Some("debug" | "release")
        ) && let Some(target) = dir.parent()
        {
            return Ok(Self {
                root: target.join("toolchain"),
                source: "cargo",
            });
        }
        Ok(Self {
            root: local,
            source: "bundled",
        })
    }

    pub(super) fn llvm(
        &self,
        inputs: &mut Inputs,
        key: &str,
        name: &str,
        var: &'static str,
    ) -> Result<PathBuf, String> {
        let (path, source) = match explicit(var)? {
            Some(p) => (p, var),
            None => (self.root.join("bin").join(name), self.source),
        };
        inputs.record(key, &path, source, executable)?;
        // Explicit tools need proof of the same capability. An identical
        // relocated binary can use the packaged metadata without a sidecar.
        let mut meta = path.with_file_name("llvm.txt");
        if source == var && !meta.try_exists().map_err(|e| e.to_string())? {
            meta = self.root.join("bin/llvm.txt");
        }
        verify_metadata(&meta, name, &inputs.digests[key], true)
            .map_err(|e| format!("{source} 无法确认 {key} 的 LLVM {LLVM} 能力，{e}"))?;
        Ok(path)
    }

    pub(super) fn runtime(&self, inputs: &mut Inputs, key: &str) -> Result<PathBuf, String> {
        let name = format!("lite_{key}.lib");
        let path = self.root.join("lib").join(&name);
        inputs.record(key, &path, self.source, archive)?;
        verify_metadata(
            &path.with_file_name("runtime.txt"),
            &name,
            &inputs.digests[key],
            false,
        )?;
        Ok(path)
    }
}

fn verify_metadata(path: &Path, name: &str, digest: &str, llvm: bool) -> Result<(), String> {
    let meta = lock::read(path)?;
    let (key, value) = if llvm {
        ("version", LLVM)
    } else {
        ("abi", ABI)
    };
    for (k, v) in [
        ("target", TRIPLE),
        (key, value),
        (&format!("sha256.{name}"), digest),
    ] {
        if meta.get(k).map(String::as_str) != Some(v) {
            return Err(format!("{} 元数据缺失或不符，期望 {k}={v}", path.display()));
        }
    }
    // setup-llvm and the independent PE import check establish this closed
    // set. Accepting a build with additional DLLs would leave unlocked inputs.
    if llvm {
        let imports = if name == "lld-link.exe" {
            "advapi32.dll,kernel32.dll,ntdll.dll,ole32.dll,oleaut32.dll,shell32.dll"
        } else {
            "advapi32.dll,kernel32.dll,ntdll.dll,ole32.dll,shell32.dll"
        };
        if meta.get(&format!("imports.{name}")).map(String::as_str) != Some(imports) {
            return Err(format!("{} 无法确认 {name} 的 DLL 依赖", path.display()));
        }
    }
    Ok(())
}

pub(super) fn native(inputs: &mut Inputs) -> Result<(), String> {
    let (file, source) = match explicit("LITE_NATIVE")? {
        Some(path) => (path, "LITE_NATIVE"),
        None => {
            let path = inputs.files["seed"].0.with_file_name("native.exe");
            if !path.try_exists().map_err(|e| e.to_string())? {
                return Ok(());
            }
            (path, "bundled")
        }
    };
    inputs.record("native", &file, source, executable)
}

fn children(dir: &Path) -> impl Iterator<Item = PathBuf> + use<> {
    fs::read_dir(dir)
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.is_dir())
}

fn version(path: &Path) -> Option<Vec<u32>> {
    path.file_name()?
        .to_str()?
        .split('.')
        .map(|s| s.parse().ok())
        .collect()
}

fn system_roots() -> impl Iterator<Item = PathBuf> + use<> {
    ["ProgramFiles", "ProgramFiles(x86)"]
        .into_iter()
        .filter_map(env::var_os)
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
}

fn visual_studio() -> Option<PathBuf> {
    system_roots()
        .flat_map(|base| children(&base.join("Microsoft Visual Studio")))
        .flat_map(|year| children(&year))
        .flat_map(|edition| children(&edition.join("VC/Tools/MSVC")))
        .filter(|dir| version(dir).is_some() && dir.join("bin/Hostx64/x64/link.exe").is_file())
        .max_by_key(|dir| (version(dir), dir.clone()))
}

fn msvc_link() -> Result<(PathBuf, &'static str), String> {
    if let Some(path) = explicit("LITE_LINK")? {
        return Ok((path, "LITE_LINK"));
    }
    if let Some(dir) = explicit("VCToolsInstallDir")? {
        return Ok((dir.join("bin/Hostx64/x64/link.exe"), "VCToolsInstallDir"));
    }
    if let Some(path) = env::var_os("PATH")
        && env::var_os("LIB").is_some()
        && let Some(link) = env::split_paths(&path)
            .filter(|p| p.is_absolute())
            .map(|p| p.join("link.exe"))
            .find(|p| p.is_file())
    {
        return Ok((link, "PATH"));
    }
    visual_studio()
        .map(|base| (base.join("bin/Hostx64/x64/link.exe"), "MSVC"))
        .ok_or_else(|| "找不到 MSVC x64 link.exe，请配置 LITE_LINK 和 LIB".into())
}

pub(super) fn msvc(inputs: &mut Inputs) -> Result<PathBuf, String> {
    let (path, source) = msvc_link()?;
    inputs.record("link", &path, source, |data| {
        // Exclude unrelated utilities named link.exe (notably Unix link).
        executable(data)
            && data
                .windows(16)
                .rev()
                .any(|s| s.eq_ignore_ascii_case(b"L\0I\0N\0K\0.\0E\0X\0E\0"))
    })?;
    for name in [
        "vcruntime140.dll",
        "vcruntime140_1.dll",
        "msvcp140.dll",
        "msvcp140_1.dll",
        "msvcp140_atomic_wait.dll",
        "tbbmalloc.dll",
        "msobj140.dll",
        "mspdb140.dll",
        "mspdbcore.dll",
        "mspdbsrv.exe",
        "mspdbst.dll",
        "msvcdis140.dll",
        "pgodb140.dll",
    ] {
        let file = path.with_file_name(name);
        if matches!(name, "vcruntime140.dll" | "msvcp140.dll")
            || file.try_exists().map_err(|e| e.to_string())?
        {
            inputs.record(&format!("dep.link.{name}"), &file, "MSVC", |b| {
                pe(b, name.ends_with(".dll"))
            })?;
        }
    }
    Ok(path)
}

fn default_lib() -> Result<Vec<PathBuf>, String> {
    let vc = explicit("VCToolsInstallDir")?
        .or_else(visual_studio)
        .ok_or("找不到 MSVC x64 CRT，请配置 LIB")?;
    let sdk = system_roots()
        .flat_map(|base| children(&base.join("Windows Kits/10/Lib")))
        .filter(|dir| {
            version(dir).is_some()
                && dir.join("um/x64/kernel32.lib").is_file()
                && dir.join("ucrt/x64/libucrt.lib").is_file()
        })
        .max_by_key(|dir| (version(dir), dir.clone()))
        .ok_or("找不到 Windows SDK x64，请配置 LIB")?;
    Ok(vec![
        vc.join("lib/x64"),
        sdk.join("ucrt/x64"),
        sdk.join("um/x64"),
    ])
}

pub(super) fn libraries(inputs: &mut Inputs) -> Result<OsString, String> {
    let (dirs, source) = match env::var_os("LIB") {
        Some(paths) => (
            env::split_paths(&paths)
                .filter(|p| !p.as_os_str().is_empty())
                .collect(),
            "LIB",
        ),
        None => (default_lib()?, "MSVC/SDK"),
    };
    if dirs.is_empty()
        || dirs
            .iter()
            .any(|p| !p.is_absolute() || p.to_str().is_none())
    {
        return Err("LIB 需要非空的绝对目录列表".into());
    }
    for &name in LIBRARIES {
        let mut found = false;
        for dir in &dirs {
            let file = dir.join(name);
            if file.try_exists().map_err(|e| format!("{name}，{e}"))? {
                inputs.record(&format!("lib.{name}"), &file, source, archive)?;
                found = true;
                break;
            }
        }
        if !found {
            return Err(format!("{source} 未找到 x64 CRT/SDK 的 {name}"));
        }
    }
    env::join_paths(dirs).map_err(|e| format!("LIB 无效，{e}"))
}
