//! Windows x64 tool discovery is a read-only operation, including for plans.
//! Only the explicit lock command publishes anything. Lock keys are logical
//! names: moving an unchanged kit does not change a build action's identity.
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    env,
    ffi::OsString,
    fs,
    path::{Path, PathBuf},
};

mod cli;
mod discover;
mod lock;
pub use cli::run;

const ABI: &str = "lite-win64-6";
const TRIPLE: &str = "x86_64-pc-windows-msvc";
const LLVM: &str = "20.1.8";
const LIBRARIES: &[&str] = &[
    "libcmt.lib",
    "libvcruntime.lib",
    "libucrt.lib",
    "oldnames.lib",
    "kernel32.lib",
    "bcrypt.lib",
    "ntdll.lib",
    "uuid.lib",
];
const RUNTIMES: &[&str] = &["rt", "gc", "rt_test", "gc_test"];

type Entries = BTreeMap<String, String>;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Inputs {
    digests: Entries,
    // Local evidence. Neither paths nor environment strings enter the lock.
    files: BTreeMap<String, (PathBuf, &'static str)>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Toolchain {
    pub opt: PathBuf,
    pub llc: PathBuf,
    pub link: PathBuf,
    pub runtime: PathBuf,
    pub gc_runtime: PathBuf,
    pub lib: OsString,
    pub seed_id: String,
    pub opt_id: String,
    pub llc_id: String,
    pub link_id: String,
    inputs: Inputs,
    linker: String,
    emit: String,
    gc: bool,
    test: bool,
}

pub fn sha256(bytes: &[u8]) -> Result<String, String> {
    lite::fingerprint(bytes)?
        .strip_prefix("sha256:")
        .map(str::to_owned)
        .ok_or_else(|| "原生工具链需 Windows x64 SHA-256".into())
}

fn standard() -> Result<String, String> {
    // Keep the external v0.7 reference lock independent of the candidate library.
    sha256(
        concat!(
            include_str!("../tests/fixtures/v07/std/ascii.lite"),
            include_str!("../tests/fixtures/v07/std/binary.lite"),
            include_str!("../tests/fixtures/v07/std/env.lite"),
            include_str!("../tests/fixtures/v07/std/fs.lite"),
            include_str!("../tests/fixtures/v07/std/identity.lite"),
            include_str!("../tests/fixtures/v07/std/io.lite"),
            include_str!("../tests/fixtures/v07/std/path.lite"),
            include_str!("../tests/fixtures/v07/std/process.lite")
        )
        .as_bytes(),
    )
}

impl Inputs {
    fn record(
        &mut self,
        key: &str,
        path: &Path,
        source: &'static str,
        check: impl FnOnce(&[u8]) -> bool,
    ) -> Result<(), String> {
        let metadata = path
            .metadata()
            .map_err(|e| format!("{source} 无法定位 {key} {}，{e}", path.display()))?;
        if !metadata.is_file() || path.to_str().is_none() || metadata.len() > 512 * 1024 * 1024 {
            return Err(format!(
                "{source} 未找到有效的 {key} 文件 {}",
                path.display()
            ));
        }
        use std::io::Read;
        let mut bytes = Vec::with_capacity(metadata.len() as usize);
        fs::File::open(path)
            .and_then(|file| file.take(metadata.len() + 1).read_to_end(&mut bytes))
            .map_err(|e| format!("{source} 无法读取 {key} {}，{e}", path.display()))?;
        if bytes.len() as u64 != metadata.len() || !check(&bytes) {
            return Err(format!(
                "{source} 所选 {key} 缺少所需 Windows x64 能力或文件格式错误，{}",
                path.display()
            ));
        }
        self.digests.insert(key.into(), sha256(&bytes)?);
        self.files.insert(key.into(), (path.to_owned(), source));
        Ok(())
    }

    fn stage(&self, name: &str) -> Result<String, String> {
        if !self.digests.contains_key(name) {
            return Ok(String::new());
        }
        let prefix = format!("dep.{name}.");
        let mut content = String::new();
        for (k, v) in &self.digests {
            if k == name
                || k.starts_with(&prefix)
                || (name == "link"
                    && (k.starts_with("lib.") || RUNTIMES.contains(&k.as_str()) || k == "linker"))
                || matches!(
                    k.as_str(),
                    "cpu" | "platform" | "abi" | "profiles" | "format"
                )
            {
                content.push_str(&format!("{k}={v}\n"));
            }
        }
        sha256(content.as_bytes())
    }
}

pub fn resolve(linker: &str, emit: &str, gc: bool, test: bool) -> Result<Toolchain, String> {
    let mut tools = Toolchain {
        linker: linker.into(),
        emit: emit.into(),
        gc,
        test,
        ..Default::default()
    };
    if !matches!(linker, "msvc" | "lld") || !matches!(emit, "llvm-ir" | "obj" | "exe") {
        return Err("工具链需要 msvc 或 lld 及 llvm-ir、obj 或 exe".into());
    }
    let seed = env::current_exe().map_err(|e| e.to_string())?;
    let kit = discover::Kit::new(&seed)?;
    let inputs = &mut tools.inputs;
    inputs.digests = lock::header();
    inputs.digests.insert("linker".into(), linker.into());
    inputs.digests.insert("std".into(), standard()?);
    inputs.record("seed", &seed, "current_exe", discover::executable)?;
    tools.seed_id = inputs.digests["seed"].clone();
    tools.opt = kit.llvm(inputs, "opt", "opt.exe", "LITE_OPT")?;
    if emit != "llvm-ir" {
        tools.llc = kit.llvm(inputs, "llc", "llc.exe", "LITE_LLC")?;
    }
    if emit == "exe" {
        tools.link = match linker {
            "lld" => kit.llvm(inputs, "link", "lld-link.exe", "LITE_LLD")?,
            _ => discover::msvc(inputs)?,
        };
        tools.lib = discover::libraries(inputs)?;
        tools.runtime = kit.runtime(inputs, if test { "rt_test" } else { "rt" })?;
        if gc {
            tools.gc_runtime = kit.runtime(inputs, if test { "gc_test" } else { "gc" })?;
        }
    }
    tools.opt_id = inputs.stage("opt")?;
    tools.llc_id = inputs.stage("llc")?;
    tools.link_id = inputs.stage("link")?;
    Ok(tools)
}

impl Toolchain {
    pub fn report(&self) -> Value {
        let files = self
            .inputs
            .files
            .iter()
            .map(|(key, (path, source))| {
                let mut item =
                    json!({"path":path,"source":source,"sha256":self.inputs.digests[key]});
                if key.starts_with("lib.") {
                    item["search_index"] = json!(
                        env::split_paths(&self.lib)
                            .position(|dir| Some(dir.as_path()) == path.parent())
                    );
                }
                (key.clone(), item)
            })
            .collect::<BTreeMap<_, _>>();
        json!({"platform":"windows-x64","abi":ABI,"target":TRIPLE,"llvm":LLVM,
            "linker":self.linker,"std":self.inputs.digests["std"],"files":files,
            "identities":{"seed":self.seed_id,"opt":self.opt_id,"llc":self.llc_id,"link":self.link_id}})
    }

    pub fn verify_lock(&self, root: &Path) -> Result<(), String> {
        lock::verify(root, &self.inputs.digests)
    }

    pub fn recheck(&self) -> Result<(), String> {
        let current = resolve(&self.linker, &self.emit, self.gc, self.test)?;
        if self != &current {
            return Err("构建期间工具链路径或内容发生变化，请重新构建".into());
        }
        Ok(())
    }
}

/// Check the executable before a locked delegation, including --version.
/// The independent backend itself checks its embedded sources and kit.
pub fn verify_native(root: &Path, native: &Path) -> Result<(), String> {
    let mut inputs = Inputs {
        digests: lock::header(),
        ..Default::default()
    };
    inputs.record("native", native, "native", discover::executable)?;
    lock::verify(root, &inputs.digests)
}
