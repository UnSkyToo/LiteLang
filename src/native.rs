//! Build tools are looked up only after a successful check. Never use a shell
//! to invoke the toolchain or interpolate user-controlled paths into commands.
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

const TRIPLE: &str = "x86_64-pc-windows-msvc";
const LLVM_DRIVER: &str = include_str!("../tools/llvm.py");

fn run(command: &mut Command, name: &str) -> Result<(), String> {
    let output = command
        .output()
        .map_err(|e| format!("无法启动 {name} ({:?})，{e}", command.get_program()))?;
    if output.status.success() {
        Ok(())
    } else {
        Err(format!(
            "{name} 失败 ({})\n{}{}",
            output.status,
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        ))
    }
}

#[cfg(windows)]
fn msvc(tool: &str) -> Result<Command, String> {
    find_msvc_tools::find(TRIPLE, tool)
        .ok_or_else(|| format!("找不到 {tool}，请安装 MSVC x64 Build Tools 和 Windows SDK"))
}

#[cfg(not(windows))]
fn msvc(_: &str) -> Result<Command, String> {
    Err("原生构建仅支持 Windows x64".into())
}

fn run_llc(exe: impl AsRef<std::ffi::OsStr>, ir: &Path, obj: &Path) -> Result<(), String> {
    run(
        Command::new(exe)
            .args(["-filetype=obj", "-O=2", &format!("-mtriple={TRIPLE}")])
            .arg(ir)
            .arg("-o")
            .arg(obj),
        "LLVM llc",
    )
}

fn llvm(ir: &Path, obj: &Path) -> Result<(), String> {
    if let Some(llc) = env::var_os("LITE_LLC") {
        return run_llc(llc, ir, obj);
    }

    // Packaged binaries have llvm/ alongside lite.exe. A Cargo build normally
    // has the compiler in target/{debug,release} and bindings in target/llvm.
    let exe = env::current_exe().map_err(|e| e.to_string())?;
    let packages = exe
        .ancestors()
        .skip(1)
        .take(2)
        .map(|dir| dir.join("llvm"))
        .find(|p| p.join("llvmlite").is_dir());
    if let Some(packages) = packages {
        let python = env::var_os("LITE_PYTHON").unwrap_or_else(|| "python".into());
        return run(
            Command::new(python)
                .args(["-I", "-B", "-S", "-c", LLVM_DRIVER])
                .arg(ir)
                .arg(obj)
                .arg(packages),
            "LLVM 20.1.8 (llvmlite 0.46.0)",
        );
    }
    run_llc("llc", ir, obj)
        .map_err(|s| format!("{s}\n请运行 tools/setup-llvm.ps1，或将 LITE_LLC 设为 llc.exe 的路径"))
}

fn write(path: &Path, contents: &str) -> Result<(), String> {
    fs::write(path, contents).map_err(|e| format!("无法写入 {}，{e}", path.display()))
}

fn clear_generated(dir: &Path, name: &str) -> Result<(), String> {
    if let Err(error) = fs::remove_file(dir.join(name))
        && error.kind() != std::io::ErrorKind::NotFound
    {
        return Err(format!("无法清除上次的 {name}，{error}"));
    }
    Ok(())
}

pub fn build(
    path: &Path,
    ir: &str,
    gc: bool,
    instrumented: bool,
    io: bool,
    lists: bool,
) -> Result<PathBuf, String> {
    let dir = std::path::absolute(path).map_err(|e| e.to_string())?;
    let stem = path
        .file_stem()
        .filter(|s| *s != "." && *s != "..")
        .ok_or_else(|| "源文件名无效".to_owned())?;
    let dir = dir.parent().unwrap().join(".lite").join(stem);
    fs::create_dir_all(&dir).map_err(|e| format!("无法创建 {}，{e}", dir.display()))?;
    // Never feed a previous result to the next stage, even if a broken
    // tool exits successfully without writing its advertised output.
    for name in [
        "program.obj",
        "core.obj",
        "list.obj",
        "io.obj",
        "gc.obj",
        "program.map",
        "program.exe",
    ] {
        clear_generated(&dir, name)?;
    }
    let ll = dir.join("program.ll");
    write(&ll, ir)?;
    llvm(&ll, &dir.join("program.obj"))?;
    write(&dir.join("lite.h"), include_str!("../runtime/lite.h"))?;
    write(&dir.join("core.c"), include_str!("../runtime/core.c"))?;
    let mut cl = msvc("cl.exe")?;
    cl.current_dir(&dir).args([
        "/nologo", "/c", "/std:c11", "/utf-8", "/W4", "/O2", "/Gy", "/MT", "core.c",
    ]);
    let mut link = msvc("link.exe")?;
    link.current_dir(&dir).args([
        "/NOLOGO",
        "/MACHINE:X64",
        "/SUBSYSTEM:CONSOLE",
        // Reserve address space for recursive parser frames. Windows commits
        // stack pages on demand, including for programs with shallow calls.
        "/STACK:67108864",
        "/INCREMENTAL:NO",
        "/OPT:REF",
        "/OPT:ICF",
        "/MAP:program.map",
        "/OUT:program.exe",
        "program.obj",
        "core.obj",
    ]);
    if instrumented {
        cl.arg("/DLITE_TEST");
    }
    for (enabled, source, object, contents) in [
        (gc, "gc.c", "gc.obj", include_str!("../runtime/gc.c")),
        (io, "io.c", "io.obj", include_str!("../runtime/io.c")),
        (
            lists,
            "list.c",
            "list.obj",
            include_str!("../runtime/list.c"),
        ),
    ] {
        if enabled {
            write(&dir.join(source), contents)?;
            cl.arg(source);
            link.arg(object);
        } else {
            clear_generated(&dir, source)?;
        }
    }
    run(&mut cl, "MSVC cl")?;
    run(&mut link, "MSVC link")?;
    let output = path.with_extension("exe");
    fs::rename(dir.join("program.exe"), &output)
        .map_err(|e| format!("无法生成 {}，{e}", output.display()))?;
    Ok(output)
}
