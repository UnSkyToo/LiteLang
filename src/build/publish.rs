use super::*;
use std::io::ErrorKind;

const LIMIT: u64 = 64 * 1024 * 1024;

pub(super) struct Publication {
    _root: Directory,
    _lite: Directory,
    pub seed: Directory,
    channel: Directory,
    pub previous: Value,
    observed: Option<Vec<u8>>,
}

fn current(channel: &Directory) -> Result<Option<Vec<u8>>, String> {
    let path = channel.path.join("current.json");
    match store::read(&path, LIMIT) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("无法读取 {}，{e}", path.display())),
    }
}

impl Publication {
    pub fn observe(root: &Path, name: &str) -> Result<Self, String> {
        let root = Directory::pin(root.to_owned())?;
        let lite = root.child(".lite", false)?;
        let seed = lite.child("seed", false)?;
        let channel = seed.child(name, false)?;
        let observed = current(&channel)?;
        let previous = match observed.as_deref() {
            Some(bytes) => {
                serde_json::from_slice(bytes).map_err(|e| format!("当前发布清单损坏，{e}"))?
            }
            None => Value::Null,
        };
        Ok(Self {
            _root: root,
            _lite: lite,
            seed,
            channel,
            observed,
            previous,
        })
    }

    pub fn manifest(&self) -> PathBuf {
        self.channel.path.join("current.json")
    }

    pub fn version(&self, build: &str) -> Result<Directory, String> {
        self.channel.child(build, true)
    }

    // The read set includes the *old pointer*, not just the input bytes.
    // Otherwise a slow request could replace a newer successful generation
    // after a source edit followed by an undo.
    pub fn commit(
        &self,
        document: &Value,
        check: impl FnOnce() -> Result<(), String>,
        status: &mut Value,
    ) -> Result<(), String> {
        let bytes = document.to_string();
        if bytes.len() as u64 > LIMIT {
            return Err("发布清单超过 64 MiB".into());
        }
        let _lock = self.channel.lock("publish.lock")?;
        if current(&self.channel)? != self.observed {
            *status = json!("superseded");
            return Err("已有较新发布代次，拒绝覆盖".into());
        }
        if let Err(e) = check() {
            *status = json!("superseded");
            return Err(e);
        }
        if current(&self.channel)? != self.observed {
            *status = json!("superseded");
            return Err("复核期间发布清单已改变".into());
        }
        store::replace(&self.manifest(), bytes.as_bytes())?;
        *status = json!("needs_review");
        if current(&self.channel)?.as_deref() != Some(bytes.as_bytes()) {
            return Err("切换发布清单后无法确认代次，请复核".into());
        }
        *status = json!("published");
        Ok(())
    }
}

// Compare the entire workspace read set, including file identity and
// missing dependencies. Do not reuse a previous semantic result here.
pub(super) fn recheck(
    analysis: &Analysis,
    tools: &BTreeMap<bool, Toolchain>,
    locked: bool,
) -> Result<(), String> {
    let s = &analysis.snapshot;
    for t in tools.values() {
        t.recheck()?;
        if locked {
            t.verify_lock(&s.root)?
        }
    }
    let fresh = workspace::snapshot(&s.request, &Overlay::new())?;
    if s.fingerprint != fresh.fingerprint {
        return Err("构建期间源码、清单、目录成员或文件身份已改变".into());
    }
    Ok(())
}
