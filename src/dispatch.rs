//! New build and verification commands. Never resolve a backend by searching
//! the project's current directory. Python is confined to external comparisons.
use serde_json::json;
use std::{
    env,
    path::{Path, PathBuf},
    process::{Command, ExitCode},
};

pub fn handles(command: &str, args: &[String]) -> bool {
    matches!(command, "toolchain" | "mir" | "verify")
        || command == "build"
            && args.iter().any(|s| {
                matches!(
                    s.as_str(),
                    "--all-targets"
                        | "--backend"
                        | "--profile"
                        | "--platform"
                        | "--emit"
                        | "--debug"
                        | "--optimize"
                        | "--jobs"
                        | "--linker"
                        | "--plan"
                        | "--why"
                        | "--timings"
                        | "--locked"
                        | "--no-cache"
                        | "--cache-bytes"
                        | "--reproducible"
                        | "--mir-opt"
                )
            })
}

fn kit() -> Result<PathBuf, String> {
    let exe = env::current_exe().map_err(|e| e.to_string())?;
    exe.parent()
        .map(Path::to_path_buf)
        .ok_or("无法定位工具目录".into())
}

fn compiler(args: &[String]) -> Result<PathBuf, String> {
    let path = if let Some(value) = env::var_os("LITE_NATIVE") {
        PathBuf::from(value)
    } else {
        kit()?.join("native.exe")
    };
    if !path.is_absolute() || !path.is_file() {
        return Err("找不到同版 native.exe，请使用随包程序或设置 LITE_NATIVE 绝对路径".into());
    }
    if args.iter().any(|s| s == "--locked") {
        let entry = args
            .windows(2)
            .find(|pair| pair[0] == "--project")
            .map(|pair| &pair[1])
            .or_else(|| {
                args.iter()
                    .find(|s| !s.starts_with('-') && s.ends_with(".lite"))
            })
            .ok_or("锁定请求需要源码或工程清单")?;
        let root = Path::new(entry).parent().ok_or("无效的源码或清单路径")?;
        crate::toolchain::verify_native(root, &path)?;
    }
    let output = Command::new(&path)
        .arg("--version")
        .output()
        .map_err(|e| format!("无法确认 native.exe 版本，{e}"))?;
    let expected = concat!("native ", env!("CARGO_PKG_VERSION"));
    if !output.status.success()
        || !output.stderr.is_empty()
        || String::from_utf8_lossy(&output.stdout).trim_end() != expected
    {
        return Err(format!("native.exe 版本不匹配，需要 {expected}"));
    }
    Ok(path)
}

fn child(command: &mut Command) -> Result<ExitCode, String> {
    let status = command.status().map_err(|e| format!("无法启动工具，{e}"))?;
    match status.code() {
        Some(n @ 0..=2) => Ok(ExitCode::from(n as u8)),
        _ => Err(format!("工具异常终止，{status}")),
    }
}

fn verify(args: &[String]) -> Result<ExitCode, String> {
    let mut modes = args.iter().filter(|arg| {
        matches!(
            arg.as_str(),
            "--mir" | "--diff" | "--random" | "--replay" | "--reduce" | "--repro" | "--bootstrap"
        )
    });
    let mode = modes.next().ok_or("verify 需要一个验证项目")?;
    if modes.next().is_some() {
        return Err("一次只能选择一个验证项目".into());
    }
    let script = match mode.as_str() {
        "--mir" => return child(Command::new(compiler(args)?).arg("verify").args(args)),
        "--bootstrap" => "v06_bootstrap.py",
        "--repro" => "v06_repro.py",
        _ => "v06_diff.py",
    };
    let bin = kit()?;
    let mut path = bin.join("tools").join(script);
    // In a source checkout Cargo's binaries are below target/{debug,release}.
    if !path.is_file()
        && bin
            .parent()
            .and_then(Path::file_name)
            .is_some_and(|s| s == "target")
        && let Some(root) = bin.parent().and_then(Path::parent)
        && root.join("Cargo.toml").is_file()
    {
        path = root.join("tools").join(script);
    }
    if !path.is_file() {
        return Err(format!("缺少验证工具 {}", path.display()));
    }
    let mut python = Command::new(env::var_os("LITE_PYTHON").unwrap_or_else(|| "python".into()));
    python.args(["-I", "-B"]).arg(path).args(args).env(
        "LITE_VERIFY_SEED",
        env::current_exe().map_err(|e| e.to_string())?,
    );
    if mode != "--repro" {
        python.env("LITE_VERIFY_NATIVE", compiler(args)?);
    }
    child(&mut python)
}

fn execute(command: &str, args: &[String], json: bool) -> Result<ExitCode, String> {
    match command {
        "toolchain" => crate::toolchain::run(args, json),
        "mir" => child(Command::new(compiler(args)?).arg("mir").args(args)),
        "verify" => verify(args),
        "build" => {
            let mut forwarded = args.to_vec();
            if let Some(i) = args.iter().position(|s| s == "--backend") {
                if args[i + 1..].iter().any(|s| s == "--backend") {
                    return Err("重复参数 --backend".into());
                }
                let backend = args.get(i + 1).ok_or("--backend 缺少值")?;
                forwarded.drain(i..i + 2);
                match backend.as_str() {
                    "selfhost" => {
                        return child(
                            Command::new(compiler(&forwarded)?)
                                .arg("build")
                                .args(forwarded),
                        );
                    }
                    "seed" => (),
                    _ => return Err("--backend 只接受 seed 或 selfhost".into()),
                }
            }
            crate::build::run(&forwarded, json)
        }
        _ => unreachable!(),
    }
}

pub fn run(command: &str, args: &[String], json: bool) -> Result<ExitCode, String> {
    let machine = json
        || args
            .iter()
            .any(|s| matches!(s.as_str(), "--json-version" | "--max-bytes"));
    match execute(command, args, machine) {
        Err(message) if machine => {
            println!(
                "{}",
                json!({"version":2,"command":command,"ok":false,"status":"tool_error",
                "diagnostics":[{"code":"E9001","severity":"error","message":message,"primary":null,"related":[]}]})
            );
            Ok(ExitCode::from(2))
        }
        result => result,
    }
}
