//! Directory enumeration supplies the spelling, never the OS's case-folding
//! lookup. Only validated components or enumerated basenames reach open().
use super::*;
use std::fs::{self, File, FileType, OpenOptions};
use std::io::{self, Read};

pub(super) const LIMIT: usize = 64 * 1024 * 1024;

type Identity = (u64, u64);

#[cfg(windows)]
fn identity(file: &File) -> io::Result<Identity> {
    use std::os::windows::io::AsRawHandle;
    // BY_HANDLE_FILE_INFORMATION. MetadataExt::file_index is still unstable.
    #[repr(C)]
    #[derive(Default)]
    struct Info {
        attributes: u32,
        times: [u32; 6],
        volume: u32,
        size: [u32; 2],
        links: u32,
        high: u32,
        low: u32,
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetFileInformationByHandle(file: *mut std::ffi::c_void, info: *mut Info) -> i32;
    }
    let mut info = Info::default();
    // SAFETY: file stays open and info has the Win32 layout.
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
        return Err(io::Error::last_os_error());
    }
    if info.attributes & 0x400 != 0 {
        return Err(io::Error::other("拒绝重解析点"));
    }
    if info.attributes & 0x10 == 0 && info.links != 1 {
        return Err(io::Error::other("拒绝硬链接"));
    }
    Ok((
        info.volume as u64,
        (info.high as u64) << 32 | info.low as u64,
    ))
}

#[cfg(unix)]
fn identity(file: &File) -> io::Result<Identity> {
    use std::os::unix::fs::MetadataExt;
    let meta = file.metadata()?;
    if meta.is_file() && meta.nlink() != 1 {
        return Err(io::Error::other("拒绝硬链接"));
    }
    Ok((meta.dev(), meta.ino()))
}

fn open(path: &Path, directory: bool) -> io::Result<(File, Identity)> {
    let expected = |meta: fs::Metadata| {
        if directory {
            meta.is_dir()
        } else {
            meta.is_file()
        }
    };
    if !expected(fs::symlink_metadata(path)?) || path.canonicalize()? != path {
        return Err(io::Error::other("需要精确路径的普通目录或文件，拒绝链接"));
    }
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // OPEN_REPARSE_POINT also rejects a link swapped in since enumeration.
        // BACKUP_SEMANTICS opens directories; hold them against rename until done.
        options
            .custom_flags(0x0020_0000 | if directory { 0x0200_0000 } else { 0 })
            .share_mode(if directory { 3 } else { 1 });
    }
    let file = options.open(path)?;
    let id = identity(&file)?;
    if !expected(file.metadata()?) {
        return Err(io::Error::other("读取时文件种类改变"));
    }
    Ok((file, id))
}

struct Directory {
    _handle: File,
    members: BTreeMap<String, FileType>,
}

pub(super) struct Disk<'a> {
    root: &'a Path,
    directories: BTreeMap<String, Directory>,
    pub identities: BTreeMap<String, Identity>,
}

impl<'a> Disk<'a> {
    pub fn new(root: &'a Path) -> Self {
        Self {
            root,
            directories: BTreeMap::new(),
            identities: BTreeMap::new(),
        }
    }

    fn directory(&mut self, relative: &str) -> Result<&Directory, String> {
        if !self.directories.contains_key(relative) {
            let path = self.root.join(PathBuf::from_iter(relative.split('/')));
            let fail = |e| format!("无法枚举目录 {}，{e}", path.display());
            let (handle, id) = open(&path, true).map_err(fail)?;
            let mut members = BTreeMap::new();
            for entry in fs::read_dir(&path).map_err(fail)? {
                let entry = entry.map_err(fail)?;
                let name = entry
                    .file_name()
                    .into_string()
                    .map_err(|_| format!("无法表示目录 {relative} 中的文件名"))?;
                members.insert(name, entry.file_type().map_err(fail)?);
            }
            self.identities.insert(relative.into(), id);
            self.directories.insert(
                relative.into(),
                Directory {
                    _handle: handle,
                    members,
                },
            );
        }
        Ok(&self.directories[relative])
    }

    pub fn sibling(&mut self, name: &str) -> Result<bool, String> {
        Ok(self
            .directory("")?
            .members
            .get(name)
            .is_some_and(|t| !t.is_dir()))
    }

    pub fn module(&mut self, source: &str, module: &str) -> Result<Vec<String>, String> {
        let mut dir = String::new();
        for part in source.split('/').chain(module.split('.')) {
            let Some(kind) = self.directory(&dir)?.members.get(part) else {
                return Ok(vec![]);
            };
            if kind.is_file() {
                return Ok(vec![]);
            }
            if !dir.is_empty() {
                dir.push('/');
            }
            dir.push_str(part);
        }
        Ok(self
            .directory(&dir)?
            .members
            .iter()
            .filter(|(file, kind)| file.ends_with(".lite") && !kind.is_dir())
            .map(|(file, _)| format!("{dir}/{file}"))
            .collect())
    }

    pub fn read(&mut self, relative: &str) -> Result<Vec<u8>, String> {
        if relative.contains(['\\', ':']) {
            return Err(format!("无效的相对路径 {relative}"));
        }
        let path = self.root.join(PathBuf::from_iter(relative.split('/')));
        let fail = |e| format!("无法读取 {relative}，{e}");
        let (file, id) = open(&path, false).map_err(fail)?;
        self.identities.insert(relative.into(), id);
        let len = file.metadata().map_err(fail)?.len();
        if len > LIMIT as u64 {
            return Err(format!("{relative} 超过 64 MiB 读取上限"));
        }
        // Confirm EOF independently of the reported size. A partial read or
        // growth beyond the limit must not become a successful prefix.
        let mut bytes = Vec::with_capacity(len as usize + 1);
        file.take(LIMIT as u64 + 1)
            .read_to_end(&mut bytes)
            .map_err(fail)?;
        if bytes.len() > LIMIT {
            return Err(format!("{relative} 超过 64 MiB 读取上限"));
        }
        Ok(bytes)
    }
}
