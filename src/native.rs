//! Seed backend. Each action runs in the caller's private staging directory.
//! Only the compatibility adapter publishes files here. The build scheduler
//! owns publication and cache keys for configured builds.
use crate::toolchain::Toolchain;
use serde_json::{Value, json};
use std::fs;
use std::io::{Read, Write};
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

mod binary;
mod compat;
#[cfg(test)]
mod tests;
#[allow(unused_imports)]
pub use compat::{build, build_target, build_target_with_instances, build_with_instances};

#[derive(Clone, Debug, Default)]
pub struct Options {
    pub optimize: String,
    pub debug: bool,
    pub reproducible: bool,
    pub gc: bool,
    pub probe: bool,
}

impl Options {
    fn pipeline(&self) -> Result<(&'static str, u8), String> {
        match self.optimize.as_str() {
            "legacy" | "" => Ok(("verify,verify", 2)),
            "fast-build" => Ok(("verify,verify", 0)),
            "speed" => Ok(("verify,default<O2>,verify", 2)),
            "size" => Ok(("verify,default<Oz>,verify", 2)),
            s => Err(format!("无效的优化配置 {s}")),
        }
    }
}

fn fresh(path: &Path) -> Result<(), String> {
    match path.symlink_metadata() {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(format!("无法检查 {}，{e}", path.display())),
        Ok(_) => Err(format!("拒绝复用已有产物 {}", path.display())),
    }
}

fn write(path: &Path, data: &[u8]) -> Result<(), String> {
    fs::File::create_new(path)
        .and_then(|mut f| {
            f.write_all(data)?;
            f.sync_all()
        })
        .map_err(|e| format!("无法写入 {}，{e}", path.display()))
}

const LIMIT: u64 = 256 * 1024 * 1024;

fn read(path: &Path) -> Result<Vec<u8>, String> {
    let info = path
        .symlink_metadata()
        .map_err(|e| format!("缺少产物 {}，{e}", path.display()))?;
    if !info.is_file() || info.len() == 0 || info.len() > LIMIT {
        return Err(format!(
            "{} 不是有效文件或超限（{} 字节）",
            path.display(),
            info.len()
        ));
    }
    let mut bytes = Vec::new();
    fs::File::open(path)
        .and_then(|f| f.take(LIMIT + 1).read_to_end(&mut bytes))
        .map_err(|e| format!("无法读取 {}，{e}", path.display()))?;
    if bytes.len() as u64 != info.len() {
        return Err(format!("读取时文件发生变化 {}", path.display()));
    }
    Ok(bytes)
}

// Use files for both diagnostic streams: large LLVM diagnostics cannot block
// the child on a full pipe or cause unbounded allocations in the driver.
fn run(dir: &Path, stage: &str, cmd: &mut Command) -> Result<Value, String> {
    let started = Instant::now();
    let out = dir.join(format!("{stage}.stdout"));
    let err = dir.join(format!("{stage}.stderr"));
    let log = |p: &Path| fs::File::create_new(p).map_err(|e| format!("{}: {e}", p.display()));
    let exe = Path::new(cmd.get_program());
    if !exe.is_absolute() {
        return Err(format!("{stage} 需要已解析的绝对路径"));
    }
    let invocation = json!({
        "stage":stage, "tool":exe,
        "argv":cmd.get_args().map(|s|s.to_string_lossy()).collect::<Vec<_>>(),
    });
    let mut child = cmd
        .current_dir(dir)
        .stdin(Stdio::null())
        .stdout(log(&out)?)
        .stderr(log(&err)?)
        .spawn()
        .map_err(|e| format!("无法启动 {invocation}，{e}"))?;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if started.elapsed() < Duration::from_secs(600) => {
                std::thread::sleep(Duration::from_millis(5));
            }
            state => {
                let _ = child.kill();
                let waited = child.wait();
                return Err(format!(
                    "{invocation} 超时或等待失败 {state:?}，回收 {waited:?}"
                ));
            }
        }
    };
    let diagnostic = |p: &Path| -> Result<String, String> {
        let mut buf = Vec::new();
        fs::File::open(p)
            .and_then(|f| f.take(65537).read_to_end(&mut buf))
            .map_err(|e| format!("读取 {stage} 诊断失败，{e}"))?;
        let mut s = String::from_utf8_lossy(&buf).into_owned();
        if buf.len() > 65536 {
            s.push_str("…（已截断）");
        }
        Ok(s)
    };
    let stdout = diagnostic(&out)?;
    let stderr = diagnostic(&err)?;
    if !status.success() {
        return Err(format!("{invocation} 失败 ({status})\n{stdout}{stderr}"));
    }
    // LLVM can silently drop malformed debug information after a warning.
    if stderr.contains("ignoring invalid debug info") {
        return Err(format!("{invocation} 调试信息无效\n{stderr}"));
    }
    let mut record = invocation;
    record["exit"] = json!(status.code());
    record["elapsed_us"] = json!(started.elapsed().as_micros());
    if !stdout.is_empty() {
        record["stdout"] = json!(stdout);
    }
    if !stderr.is_empty() {
        record["stderr"] = json!(stderr);
    }
    for log in [out, err] {
        fs::remove_file(&log).map_err(|e| format!("清理 {} 失败，{e}", log.display()))?;
    }
    Ok(record)
}

fn command(path: &Path) -> Command {
    let mut cmd = Command::new(path);
    cmd.env_clear();
    for key in ["SystemRoot", "TEMP", "TMP"] {
        if let Some(v) = std::env::var_os(key) {
            cmd.env(key, v);
        }
    }
    cmd
}

fn entry(ir: &str) -> Result<&'static str, String> {
    if ir.is_empty()
        || ir.len() as u64 > LIMIT
        || ir.contains('\0')
        || !ir
            .lines()
            .any(|l| l.trim() == r#"target triple = "x86_64-pc-windows-msvc""#)
    {
        return Err("LLVM IR 无效、超限或目标平台不符".into());
    }
    let mut found = None;
    for def in ir.lines().filter(|l| l.starts_with("define ")) {
        let name = if def.contains(" @main(") {
            "main"
        } else if def.contains(" @wmain(") {
            "wmain"
        } else {
            continue;
        };
        if found.replace(name).is_some() {
            return Err("LLVM IR 重复入口".into());
        }
    }
    found.ok_or_else(|| "LLVM IR 缺少入口".into())
}

fn runtime_calls(ir: &str) -> (bool, bool) {
    let mut gc = false;
    let mut report = false;
    for line in ir.lines().filter(|l| l.starts_with(' ')) {
        gc |= line.contains("call void @lite_gc_collect(")
            || line.contains("call void @lite_gc_probe(");
        report |= line.contains("call void @lite_report(");
    }
    (gc, report)
}

fn module(
    dir: &Path,
    ir: &str,
    tools: &Toolchain,
    opts: &Options,
    passes: &str,
) -> Result<Value, String> {
    let expected = entry(ir)?;
    if runtime_calls(ir) != (opts.gc, opts.probe) {
        return Err("LLVM IR 的 GC 或探针与计划不符".into());
    }
    fresh(&dir.join("verified.ll"))?;
    write(&dir.join("program.ll"), ir.as_bytes())?;
    let evidence = run(
        dir,
        "opt",
        command(&tools.opt)
            .arg("-S")
            .arg(format!("-passes={passes}"))
            .args(["program.ll", "-o", "verified.ll"]),
    )?;
    let bytes = read(&dir.join("verified.ll"))?;
    let verified = std::str::from_utf8(&bytes).map_err(|_| "verified.ll 不是 UTF-8")?;
    if entry(verified)? != expected || !verified.ends_with('\n') {
        return Err("verified.ll 入口不符或输出不完整".into());
    }
    let (collect, report) = runtime_calls(verified);
    Ok(
        json!({"opt":evidence,"pipeline":passes,"entry":expected,"verified_bytes":bytes.len(),
        "verified_collect":collect,"verified_report":report}),
    )
}

pub fn verify(dir: &Path, ir: &str, tools: &Toolchain, opts: &Options) -> Result<Value, String> {
    opts.pipeline()?;
    module(dir, ir, tools, opts, "verify,verify")
}

pub fn object(dir: &Path, ir: &str, tools: &Toolchain, opts: &Options) -> Result<Value, String> {
    let (passes, level) = opts.pipeline()?;
    fresh(&dir.join("program.obj"))?;
    let mut evidence = module(dir, ir, tools, opts, passes)?;
    evidence["llc"] = run(
        dir,
        "llc",
        command(&tools.llc)
            .args([
                "-filetype=obj",
                "-mtriple=x86_64-pc-windows-msvc",
                "-mcpu=x86-64",
            ])
            .arg(format!("-O={level}"))
            .args(["verified.ll", "-o", "program.obj"]),
    )?;
    let info = binary::object(&read(&dir.join("program.obj"))?, opts)?;
    if info["entry"] != evidence["entry"] {
        return Err("COFF 与 LLVM 入口不符".into());
    }
    if evidence["verified_report"] != info["report"]
        || (evidence["verified_collect"] == true && info["tracing"] != true)
    {
        return Err("COFF 缺少已验证的运行库调用".into());
    }
    evidence["machine_level"] = json!(level);
    evidence["coff"] = info;
    Ok(evidence)
}

pub fn link(dir: &Path, tools: &Toolchain, opts: &Options) -> Result<Value, String> {
    link_with(dir, tools, opts, &[])
}

fn link_with(
    dir: &Path,
    tools: &Toolchain,
    opts: &Options,
    members: &[&str],
) -> Result<Value, String> {
    let info = binary::object(&read(&dir.join("program.obj"))?, opts)?;
    for output in ["program.exe", "program.map", "program.pdb"] {
        fresh(&dir.join(output))?;
    }
    let mut cmd = command(&tools.link);
    cmd.env("LIB", &tools.lib).args([
        "/NOLOGO",
        "/WX",
        "/MACHINE:X64",
        "/SUBSYSTEM:CONSOLE",
        "/STACK:67108864",
        "/INCREMENTAL:NO",
        "/OPT:REF",
        if opts.optimize == "fast-build" {
            "/OPT:NOICF"
        } else {
            "/OPT:ICF"
        },
        "/OUT:program.exe",
        "/MAP:program.map",
    ]);
    if opts.reproducible || members.is_empty() {
        cmd.arg("/Brepro");
    }
    if opts.debug {
        cmd.args(["/DEBUG:FULL", "/PDB:program.pdb", "/PDBALTPATH:program.pdb"]);
        if tools.report()["linker"] == "lld" {
            // Otherwise LLD folds the random staging directory into the PDB
            // and consequently into the executable's CodeView GUID.
            cmd.arg(r"/pdbsourcepath:C:\lite");
        }
    }
    cmd.arg("program.obj").args(members).arg(&tools.runtime);
    if opts.gc {
        cmd.arg(&tools.gc_runtime);
    }
    cmd.args(["libcmt.lib", "kernel32.lib"]);
    let invocation = run(dir, "link", &mut cmd)?;
    let map = read(&dir.join("program.map"))?;
    let map = String::from_utf8_lossy(&map);
    let entry = info["entry"].as_str().unwrap();
    if !map
        .lines()
        .any(|line| line.contains("program.obj") && line.split_whitespace().any(|s| s == entry))
        || info["tracing"] != map.split_whitespace().any(|s| s.starts_with("lite_gc_"))
        || info["report"] != map.split_whitespace().any(|s| s == "lite_report")
    {
        return Err("program.map 入口、GC 或探针符号与计划不符".into());
    }
    let pdb = opts
        .debug
        .then(|| read(&dir.join("program.pdb")))
        .transpose()?;
    let pe = binary::image(&read(&dir.join("program.exe"))?, pdb.as_deref())?;
    Ok(json!({"link":invocation,"image":pe,"coff":info,"gc":opts.gc,"probe":opts.probe}))
}
