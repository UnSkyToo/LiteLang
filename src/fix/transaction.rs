//! Commit only to a verified open file, never reopen a path for truncation.
//! On Windows an exclusive handle protects the compare/write/restore window
//! and preserves the file's ACL. Between files we deliberately release it:
//! another editor's intervening changes must survive even a failed rollback.
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

#[derive(Debug, PartialEq, Eq)]
struct Identity(u64, u64);

#[cfg(windows)]
fn identity(file: &File) -> io::Result<Identity> {
    use std::os::windows::io::AsRawHandle;
    // BY_HANDLE_FILE_INFORMATION consists of DWORDs and three FILETIMEs.
    // MetadataExt's file_index and number_of_links are still unstable.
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
        fn GetFileInformationByHandle(file: *mut std::ffi::c_void, info: *mut Info) -> i32;
    }
    let mut info = Info::default();
    // SAFETY: the borrowed file stays open and info has the Win32 layout.
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
        return Err(io::Error::last_os_error());
    }
    if info.attributes & 0x400 != 0 || info.links != 1 {
        return Err(io::Error::other("拒绝重解析点或硬链接"));
    }
    Ok(Identity(
        info.volume as u64,
        (info.index_high as u64) << 32 | info.index_low as u64,
    ))
}

#[cfg(unix)]
fn identity(file: &File) -> io::Result<Identity> {
    use std::os::unix::fs::MetadataExt;
    let meta = file.metadata()?;
    if meta.nlink() != 1 {
        return Err(io::Error::other("拒绝硬链接"));
    }
    Ok(Identity(meta.dev(), meta.ino()))
}

fn open(path: &Path, write: bool) -> io::Result<(File, Identity)> {
    if !fs::symlink_metadata(path)?.is_file() || path.canonicalize()?.parent() != path.parent() {
        return Err(io::Error::other("拒绝链接或项目外路径"));
    }
    let mut options = OpenOptions::new();
    options.read(true).write(write);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // FILE_FLAG_OPEN_REPARSE_POINT; do not follow a swapped symlink.
        options
            .custom_flags(0x0020_0000)
            .share_mode(if write { 0 } else { 1 });
    }
    let file = options.open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file() || (write && meta.permissions().readonly()) {
        return Err(io::Error::other("需要可写的普通文件"));
    }
    #[cfg(unix)]
    if write {
        file.try_lock()?;
    }
    let id = identity(&file)?;
    Ok((file, id))
}

fn read(file: &mut File) -> io::Result<Vec<u8>> {
    let mut data = vec![];
    file.rewind()?;
    file.read_to_end(&mut data)?;
    Ok(data)
}

pub(crate) struct Input {
    relative: String,
    path: PathBuf,
    id: Identity,
    pub original: Vec<u8>,
    pub updated: Option<Vec<u8>>,
    pub status: &'static str,
    pub backup: Option<PathBuf>,
    backup_id: Option<Identity>,
    pub error: Option<String>,
}

impl Input {
    /// dir must be the canonical directory of the CLI entry.
    pub fn capture(dir: &Path, name: &str) -> io::Result<Self> {
        let relative = Path::new(name);
        if relative.file_name() != Some(relative.as_os_str())
            || !name.ends_with(".lite")
            || name.contains([':', '\\', '/'])
        {
            return Err(io::Error::other("需要同目录的 .lite 源文件"));
        }
        Self::capture_relative(dir, name)
    }

    /// The caller pins directories before capturing any project inputs.
    pub(crate) fn capture_relative(dir: &Path, name: &str) -> io::Result<Self> {
        if !valid_relative(name) {
            return Err(io::Error::other("无效的项目相对路径"));
        }
        let path = dir.join(PathBuf::from_iter(name.split('/')));
        if path.parent().unwrap().canonicalize()? != path.parent().unwrap() {
            return Err(io::Error::other("拒绝链接或项目外路径"));
        }
        let (mut file, id) = open(&path, false)?;
        Ok(Self {
            relative: name.to_owned(),
            path,
            id,
            original: read(&mut file)?,
            updated: None,
            status: "unchanged",
            backup: None,
            backup_id: None,
            error: None,
        })
    }

    pub fn name(&self) -> &str {
        &self.relative
    }

    pub fn result(&self) -> &[u8] {
        self.updated.as_deref().unwrap_or(&self.original)
    }

    fn verify(&self, expected: &[u8], write: bool) -> io::Result<File> {
        let (mut file, id) = open(&self.path, write)?;
        if id != self.id || read(&mut file)? != expected {
            return Err(io::Error::other("文件身份或内容已变更"));
        }
        Ok(file)
    }

    fn save(&mut self) -> io::Result<()> {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        loop {
            let index = NEXT.fetch_add(1, Ordering::Relaxed);
            let path = self
                .path
                .with_file_name(format!(".lite-fix-{}-{index}.bak", std::process::id()));
            let mut options = OpenOptions::new();
            options.write(true).create_new(true);
            #[cfg(windows)]
            {
                use std::os::windows::fs::OpenOptionsExt;
                options.share_mode(0);
            }
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                options.mode(0o600);
            }
            match options.open(&path) {
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e),
                Ok(mut file) => {
                    self.backup = Some(path);
                    self.backup_id = Some(identity(&file)?);
                    file.write_all(&self.original)?;
                    return file.sync_all();
                }
            }
        }
    }

    fn failure(&mut self, status: &'static str, error: io::Error) -> String {
        self.status = status;
        self.error = Some(error.to_string());
        format!("{}，{error}", self.name())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Step {
    Snapshot,
    Writing(usize),
    Readback(usize),
    Replaced(usize),
    FinalCheck,
    Rollback(usize),
}

fn overwrite(
    file: &mut File,
    expected: &Identity,
    bytes: &[u8],
    mut during: impl FnMut(bool) -> io::Result<()>,
) -> io::Result<()> {
    let validate = |file: &File| {
        if identity(file)? != *expected {
            return Err(io::Error::other("写入期间文件身份已变更"));
        }
        Ok(())
    };
    validate(file)?;
    file.rewind()?;
    // Exercise a real partial write in tests, without splitting normal I/O.
    let split = if cfg!(test) {
        bytes.len().div_ceil(2)
    } else {
        0
    };
    file.write_all(&bytes[..split])?;
    during(false)?;
    validate(file)?;
    file.write_all(&bytes[split..])?;
    file.set_len(bytes.len() as u64)?;
    file.sync_all()?;
    during(true)?;
    validate(file)?;
    if read(file)? != bytes {
        return Err(io::Error::other("写入后字节不符"));
    }
    Ok(())
}

pub(crate) type Hook<'a> = dyn FnMut(Step) -> io::Result<()> + 'a;

pub(crate) fn valid_relative(name: &str) -> bool {
    !name.contains([':', '\\', '\0'])
        && name
            .split('/')
            .all(|s| !s.is_empty() && !s.ends_with(['.', ' ']))
}

// On Windows hold the directory chain without FILE_SHARE_DELETE, so the
// verified parent of a source or backup cannot be renamed out from under us.
pub(crate) fn pin_directory(path: &Path) -> io::Result<File> {
    if !fs::symlink_metadata(path)?.is_dir() || path.canonicalize()? != path {
        return Err(io::Error::other("目录不是原始项目目录"));
    }
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT
        options.custom_flags(0x0220_0000).share_mode(3);
    }
    let dir = options.open(path)?;
    let metadata = dir.metadata()?;
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if metadata.file_attributes() & 0x400 != 0 {
            return Err(io::Error::other("拒绝目录重解析点"));
        }
    }
    if !metadata.is_dir() {
        return Err(io::Error::other("无效源码目录"));
    }
    Ok(dir)
}

fn remove_backup(path: &Path, input: &Input) -> io::Result<()> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // GENERIC_READ | DELETE; hold this exact file until disposition.
        options
            .access_mode(0x8001_0000)
            .custom_flags(0x0020_0000)
            .share_mode(0);
    }
    if !fs::symlink_metadata(path)?.is_file() {
        return Err(io::Error::other("备份路径已变更"));
    }
    let mut file = options.open(path)?;
    if input.backup_id.as_ref() != Some(&identity(&file)?) || read(&mut file)? != input.original {
        return Err(io::Error::other("备份不完整或已变更"));
    }
    #[cfg(windows)]
    {
        use std::os::windows::io::AsRawHandle;
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn SetFileInformationByHandle(
                file: *mut std::ffi::c_void,
                class: i32,
                info: *const u32,
                len: u32,
            ) -> i32;
        }
        // SAFETY: FileDispositionInfo (4) takes one BOOL and the handle and
        // disposition remain valid throughout the synchronous call.
        if unsafe { SetFileInformationByHandle(file.as_raw_handle(), 4, &1, 4) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }
    #[cfg(not(windows))]
    fs::remove_file(path)
}

fn replace(
    inputs: &mut [Input],
    hook: &mut Hook,
    check: &mut dyn FnMut(bool) -> Result<(), String>,
) -> Result<(), String> {
    hook(Step::Snapshot).map_err(|e| e.to_string())?;
    for input in &mut *inputs {
        input
            .verify(&input.original, input.updated.is_some())
            .map_err(|e| input.failure("failed", e))?;
    }
    check(false)?;
    for input in inputs.iter_mut().filter(|i| i.updated.is_some()) {
        input.save().map_err(|e| input.failure("failed", e))?;
    }
    for (index, input) in inputs.iter_mut().enumerate() {
        let Some(bytes) = input.updated.as_deref() else {
            continue;
        };
        let mut file = match input.verify(&input.original, true) {
            Ok(file) => file,
            Err(e) => return Err(input.failure("failed", e)),
        };
        if let Err(write_error) = overwrite(&mut file, &input.id, bytes, |reading| {
            hook(if reading {
                Step::Readback(index)
            } else {
                Step::Writing(index)
            })
        }) {
            // A failed write can leave an arbitrary prefix. Restore while
            // the same exclusive handle still rules out an external update.
            if let Err(e) = hook(Step::Rollback(index))
                .and_then(|_| overwrite(&mut file, &input.id, &input.original, |_| Ok(())))
            {
                return Err(input.failure(
                    "rollback_failed",
                    io::Error::other(format!("{write_error}，回滚失败，{e}")),
                ));
            }
            return Err(input.failure("rolled_back", write_error));
        }
        drop(file);
        input.status = "applied";
        hook(Step::Replaced(index)).map_err(|e| e.to_string())?;
    }
    hook(Step::FinalCheck).map_err(|e| e.to_string())?;
    // Hold each read handle until the complete set is verified. On Windows
    // the last read therefore observes one consistent set of input files.
    let mut verified = Vec::with_capacity(inputs.len());
    for input in inputs {
        match input.verify(input.result(), false) {
            Ok(file) => verified.push(file),
            Err(e) => {
                if input.status == "applied" {
                    // Rollback will independently revalidate this file.
                    return Err(format!("{}，{e}", input.name()));
                }
                return Err(input.failure("failed", e));
            }
        }
    }
    check(true)
}

#[cfg(test)]
pub(super) fn commit(inputs: &mut [Input], hook: &mut Hook) -> Result<(), String> {
    commit_checked(inputs, hook, |_| Ok(()))
}

pub(crate) fn commit_checked(
    inputs: &mut [Input],
    hook: &mut Hook,
    mut check: impl FnMut(bool) -> Result<(), String>,
) -> Result<(), String> {
    let mut errors = vec![];
    if let Err(e) = replace(inputs, hook, &mut check) {
        errors.push(e);
        for (index, input) in inputs.iter_mut().enumerate().rev() {
            if input.status != "applied" {
                continue;
            }
            let result = hook(Step::Rollback(index))
                .and_then(|_| input.verify(input.result(), true))
                .and_then(|mut f| overwrite(&mut f, &input.id, &input.original, |_| Ok(())));
            match result {
                Ok(()) => input.status = "rolled_back",
                Err(e) => errors.push(input.failure("rollback_failed", e)),
            }
        }
    }
    for input in inputs {
        if input.status == "rollback_failed" {
            if let Some(path) = &input.backup {
                errors.push(format!(
                    "{} 回滚失败，已保留备份 {}",
                    input.name(),
                    path.display()
                ));
            }
            continue;
        }
        if let Some(path) = &input.backup {
            // Never remove a backup which someone else has edited.
            let cleanup = remove_backup(path, input);
            if let Err(e) = cleanup {
                errors.push(format!("无法清理备份 {}，{e}", path.display()));
            } else {
                input.backup = None;
            }
        }
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors.join("；"))
    }
}

#[cfg(test)]
#[path = "transaction_tests.rs"]
mod tests;
