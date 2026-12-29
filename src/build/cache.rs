//! An action stripe is held during production. A separate, short catalog
//! lock protects blob references while materializing a private copy or
//! installing an index. Never hold the catalog while waiting on a stripe.
use super::*;
use std::collections::BTreeMap;
use std::time::SystemTime;

pub(super) type Files = BTreeMap<String, Vec<u8>>;
pub(super) const MAX_FILE: u64 = 512 * 1024 * 1024;
pub(super) const INDEX_LIMIT: u64 = 64 * 1024;

pub(super) fn describe(files: &Files) -> Result<Value, String> {
    let mut out = json!({});
    for (name, data) in files {
        if data.is_empty() || data.len() as u64 > MAX_FILE {
            return Err(format!("产物为空或过大 {name}"));
        }
        out[name] = json!({"bytes":data.len(),"id":hash(data)?});
    }
    Ok(out)
}

fn valid(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
}

fn parse_index(path: &Path, key: &str) -> Option<Value> {
    let bytes = store::read(path, INDEX_LIMIT).ok()?;
    let v: Value = serde_json::from_slice(&bytes).ok()?;
    let info = &v["info"];
    if info["version"] != 1 || info["key"] != key || digest(info).ok()? != v["checksum"] {
        return None;
    }
    let entries = info["files"].as_object()?;
    if entries.is_empty() || entries.len() > 4 {
        return None;
    }
    for f in entries.values() {
        if !valid(f["id"].as_str()?) || !(1..=MAX_FILE).contains(&f["bytes"].as_u64()?) {
            return None;
        }
    }
    Some(info["files"].clone())
}

pub(super) struct Cache {
    pub dir: Option<Directory>,
    pub capacity: u64,
}

impl Cache {
    fn load(&self, key: &str, names: &[&str]) -> Result<Files, &'static str> {
        let dir = &self.dir.as_ref().unwrap().path;
        let index = dir.join(format!("{key}.json"));
        if !index.exists() {
            return Err("not_found");
        }
        let meta = parse_index(&index, key).ok_or("invalid_index")?;
        if meta.as_object().unwrap().len() != names.len() {
            return Err("invalid_index");
        }
        let mut files = Files::new();
        for name in names {
            let id = meta[name]["id"].as_str().ok_or("invalid_index")?;
            let len = meta[name]["bytes"].as_u64().ok_or("invalid_index")?;
            let data =
                store::read(&dir.join(format!("{id}.blob")), len).map_err(|_| "invalid_blob")?;
            if data.len() as u64 != len || hash(&data).as_deref() != Ok(id) {
                return Err("invalid_blob");
            }
            files.insert(name.to_string(), data);
        }
        if let Ok(f) = store::open_file(&index, true) {
            let _ = f.set_modified(SystemTime::now());
        }
        Ok(files)
    }

    fn install(
        &self,
        dir: &Directory,
        key: &str,
        files: &Files,
        meta: &Value,
    ) -> Result<(), String> {
        let info = json!({"version":1,"key":key,"files":meta});
        let bytes = json!({"checksum":digest(&info)?,"info":info}).to_string();
        if files.values().map(|d| d.len() as u64).sum::<u64>() + bytes.len() as u64 > self.capacity
        {
            return Ok(());
        }
        let _guard = dir.lock("catalog.lock")?;
        for (name, data) in files {
            let blob = dir
                .path
                .join(format!("{}.blob", meta[name]["id"].as_str().unwrap()));
            if !store::read(&blob, data.len() as u64).is_ok_and(|found| found == *data) {
                store::replace(&blob, data)?;
            }
        }
        // The index becomes visible only after the entire group is readable.
        store::replace(&dir.path.join(format!("{key}.json")), bytes.as_bytes())
    }

    pub fn action(
        &self,
        phase: &str,
        input: Value,
        names: &[&str],
        log: &mut Vec<Value>,
        produce: impl FnOnce() -> Result<(Files, Value), String>,
    ) -> Result<Files, String> {
        let start = Instant::now();
        let key = digest(&json!({"schema":"lite.seed.1","phase":phase,"input":input}))?;
        let mut event =
            json!({"phase":phase,"key":key,"inputs":input,"result":"failed","waited":false});
        let result = (|| {
            let mut reason = "disabled";
            let _stripe;
            if let Some(dir) = &self.dir {
                _stripe = dir.lock(&format!("producer-{}.lock", &key[..2]))?;
                event["waited"] = json!(_stripe.1);
                let _guard = dir.lock("catalog.lock")?;
                match self.load(&key, names) {
                    Ok(files) => {
                        event["result"] = json!("hit");
                        event["reason"] = json!(if _stripe.1 {
                            "waited_for_producer"
                        } else {
                            "unchanged_inputs"
                        });
                        event["files"] = describe(&files)?;
                        return Ok(files);
                    }
                    Err(miss) => reason = miss,
                }
            }
            event["reason"] = json!(reason);
            let (files, evidence) = produce()?;
            if files.len() != names.len() || !names.iter().all(|n| files.contains_key(*n)) {
                return Err(format!("{phase} 缺少必要产物"));
            }
            let meta = describe(&files)?;
            if let Some(dir) = &self.dir {
                self.install(dir, &key, &files, &meta)?;
            }
            event["files"] = meta;
            event["result"] = json!("rebuilt");
            event["evidence"] = evidence;
            Ok(files)
        })();
        event["elapsed_us"] = json!(start.elapsed().as_micros());
        log.push(event);
        result.map_err(|e: String| format!("{phase}: {e}"))
    }

    // Keep most recently used records first, charging each shared blob once.
    // Materialized actions hold their own bytes, never an unprotected path.
    pub fn trim(&self) -> Result<Value, String> {
        let Some(dir) = &self.dir else {
            return Ok(json!({"enabled":false}));
        };
        let _guard = dir.lock("catalog.lock")?;
        let mut records = Vec::new();
        let mut blobs = BTreeMap::new();
        let mut entries = 0;
        let fail = |e| format!("缓存回收失败，{e}");
        for entry in fs::read_dir(&dir.path).map_err(fail)? {
            let entry = entry.map_err(fail)?;
            let name = entry.file_name();
            let Some((id, ext)) = name.to_str().and_then(|n| n.split_once('.')) else {
                continue;
            };
            if !valid(id) || !entry.file_type().map_err(fail)?.is_file() {
                continue;
            }
            let stat = entry.metadata().map_err(fail)?;
            match ext {
                "json" => records.push((
                    stat.modified().map_err(fail)?,
                    id.to_string(),
                    entry.path(),
                    stat.len(),
                )),
                "blob" => {
                    blobs.insert(id.to_string(), (entry.path(), stat.len()));
                }
                _ => (),
            }
        }
        records.sort_unstable();
        let mut bytes = 0;
        let mut kept = std::collections::BTreeSet::new();
        for (_, key, path, size) in records.into_iter().rev() {
            if let Some(files) = parse_index(&path, &key) {
                let ids: std::collections::BTreeSet<_> = files
                    .as_object()
                    .unwrap()
                    .values()
                    .map(|f| f["id"].as_str().unwrap().to_owned())
                    .collect();
                let mut cost = size;
                if ids.iter().all(|id| blobs.contains_key(id)) {
                    for id in ids.difference(&kept) {
                        cost += blobs[id].1;
                    }
                    if bytes + cost <= self.capacity {
                        kept.extend(ids);
                        bytes += cost;
                        entries += 1;
                        continue;
                    }
                }
            }
            fs::remove_file(path).map_err(fail)?;
        }
        for (id, (path, _)) in blobs {
            if !kept.contains(&id) {
                fs::remove_file(path).map_err(fail)?
            }
        }
        Ok(json!({"enabled":true,"entries":entries,"bytes":bytes,"capacity":self.capacity}))
    }
}
