//! Filesystem primitives for cooperating seed builders. Hold the Windows
//! directory handles without FILE_SHARE_DELETE until installation is over.
use super::*;
use std::fs::{File, OpenOptions};
use std::io::{self, Read, Write};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

pub(super) fn unique() -> String {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let tick = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    format!(
        "{:x}-{tick:x}-{:x}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    )
}

fn normal(path: &Path, directory: bool) -> io::Result<()> {
    let m = fs::symlink_metadata(path)?;
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if m.file_attributes() & 0x400 != 0 {
            return Err(io::Error::other("拒绝重解析点"));
        }
    }
    if !(if directory { m.is_dir() } else { m.is_file() }) || path.canonicalize()? != path {
        return Err(io::Error::other("需要精确的普通路径，拒绝链接或别名"));
    }
    Ok(())
}

// MetadataExt::number_of_links is still unstable on Windows. Check the
// opened handle before using it for coordination or touching LRU metadata.
#[cfg(windows)]
fn single_file(file: &File) -> io::Result<()> {
    use std::os::windows::io::AsRawHandle;
    #[repr(C)]
    #[derive(Default)]
    struct Info {
        attributes: u32,
        times: [u32; 6],
        volume: u32,
        size: [u32; 2],
        links: u32,
        index_high: u32,
        index_low: u32,
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetFileInformationByHandle(handle: *mut std::ffi::c_void, info: *mut Info) -> i32;
    }
    let mut info = Info::default();
    // SAFETY: Info has the layout of BY_HANDLE_FILE_INFORMATION. Both it
    // and the borrowed file handle are live for the entire synchronous call.
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
        return Err(io::Error::last_os_error());
    }
    if info.links != 1 || info.attributes & (0x400 | 0x10) != 0 {
        return Err(io::Error::other("拒绝硬链接、目录或重解析点"));
    }
    Ok(())
}

#[cfg(not(windows))]
fn single_file(file: &File) -> io::Result<()> {
    use std::os::unix::fs::MetadataExt;
    if file.metadata()?.nlink() != 1 {
        return Err(io::Error::other("拒绝硬链接"));
    }
    Ok(())
}

pub(super) fn open_file(path: &Path, write: bool) -> io::Result<File> {
    normal(path, false)?;
    let mut opts = OpenOptions::new();
    opts.read(true).write(write);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        opts.custom_flags(0x0020_0000);
    }
    let file = opts.open(path)?;
    single_file(&file)?;
    Ok(file)
}

pub(super) struct Directory {
    pub path: PathBuf,
    _pin: File,
}

impl Directory {
    pub fn pin(path: PathBuf) -> Result<Self, String> {
        let fail = |e| format!("无法保护目录 {}，{e}", path.display());
        let mut opts = OpenOptions::new();
        opts.read(true);
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            opts.custom_flags(0x0200_0000 | 0x0020_0000).share_mode(3);
        }
        let handle = opts.open(&path).map_err(fail)?;
        normal(&path, true).map_err(fail)?;
        Ok(Self { path, _pin: handle })
    }

    pub fn child(&self, name: &str, exclusive: bool) -> Result<Self, String> {
        let path = self.path.join(name);
        match fs::create_dir(&path) {
            Ok(()) => (),
            Err(e) if !exclusive && e.kind() == io::ErrorKind::AlreadyExists => (),
            Err(e) => return Err(format!("无法创建 {}，{e}", path.display())),
        }
        Self::pin(path)
    }

    // The OS releases the lock when a producer or a waiting process exits.
    // Never delete the lock file. A replacement inode would split the queue.
    pub fn lock(&self, name: &str) -> Result<(File, bool), String> {
        let path = self.path.join(name);
        let mut opts = OpenOptions::new();
        opts.create(true).read(true).write(true).truncate(false);
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            opts.custom_flags(0x0020_0000).share_mode(3);
        }
        let fail = |e| format!("无法锁定 {}，{e}", path.display());
        let file = opts.open(&path).map_err(fail)?;
        normal(&path, false).map_err(fail)?;
        single_file(&file).map_err(fail)?;
        let waited = match file.try_lock() {
            Ok(()) => false,
            Err(fs::TryLockError::WouldBlock) => {
                file.lock().map_err(fail)?;
                true
            }
            Err(fs::TryLockError::Error(e)) => return Err(fail(e)),
        };
        Ok((file, waited))
    }

    // Only delete files with names owned by this invocation. In particular
    // never recursively remove unexpected directories left by a tool.
    pub fn cleanup(self, names: &[&str]) -> Result<(), String> {
        for name in names {
            let path = self.path.join(name);
            match normal(&path, false) {
                Ok(()) => fs::remove_file(&path)
                    .map_err(|e| format!("无法清理 {}，{e}", path.display()))?,
                Err(e) if e.kind() == io::ErrorKind::NotFound => (),
                Err(e) => return Err(format!("保留 {}，{e}", path.display())),
            }
        }
        drop(self._pin);
        fs::remove_dir(&self.path).map_err(|e| format!("保留 {}，{e}", self.path.display()))
    }
}

pub(super) fn read(path: &Path, limit: u64) -> io::Result<Vec<u8>> {
    let file = open_file(path, false)?;
    contents(&file, limit)
}

// Keep validated candidates read-only until the group pointer is visible.
// This includes the time spent waiting behind another publisher.
pub(super) fn pin_artifact(path: &Path, limit: u64) -> io::Result<(File, Vec<u8>)> {
    normal(path, false)?;
    let mut opts = OpenOptions::new();
    opts.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        opts.custom_flags(0x0020_0000).share_mode(1);
    }
    let file = opts.open(path)?;
    single_file(&file)?;
    let data = contents(&file, limit)?;
    Ok((file, data))
}

fn contents(file: &File, limit: u64) -> io::Result<Vec<u8>> {
    let len = file.metadata()?.len();
    if len > limit {
        return Err(io::Error::other("文件超过上限"));
    }
    let mut bytes = Vec::with_capacity(len as usize);
    file.take(limit + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 != len {
        return Err(io::Error::other("读取时文件大小改变"));
    }
    Ok(bytes)
}

pub(super) fn write_new(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let fail = |e| format!("无法写入 {}，{e}", path.display());
    let mut file = File::create_new(path).map_err(fail)?;
    file.write_all(bytes).map_err(fail)?;
    file.sync_all().map_err(fail)?;
    drop(file);
    if read(path, bytes.len() as u64).map_err(fail)? != bytes {
        return Err(format!("写入复核失败 {}", path.display()));
    }
    Ok(())
}

pub(super) fn replace(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let tmp = path.with_file_name(format!(".tmp-{}", unique()));
    write_new(&tmp, bytes)?;
    fs::rename(&tmp, path)
        .map_err(|e| format!("无法切换 {}，保留 {}，{e}", path.display(), tmp.display()))
}
