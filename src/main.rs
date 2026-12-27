mod native;

use lite::{ast::Span, diag::Diagnostic, report};
use serde_json::json;
use std::{env, fs, path::Path, process::ExitCode};

const USAGE: &str = "lite check FILE.lite [--no-gc] [--json]
lite api   FILE.lite [--no-gc] [--json]
lite build FILE.lite [--no-gc] [--json] [--test-runtime]

--no-gc         拒绝从 Main 可达的追踪式 GC 依赖
--json          写出版本 1 的 JSON 结果，api 默认启用
--test-runtime  仅用于验收，强制回收并向 stderr 报告分配与存活计数";

fn main() -> ExitCode {
    let args = env::args().skip(1).collect::<Vec<_>>();
    let json = args.iter().any(|s| s == "--json") || args.first().is_some_and(|s| s == "api");
    match run(&args, json) {
        Ok(code) => code,
        Err(message) => {
            if json {
                println!(
                    "{}",
                    json!({
                        "version":1, "ok": false, "diagnostics":[{
                            "code":"E9001", "severity":"error", "message":message,
                            "primary": null, "related":[], "suggestions":[]
                        }]
                    })
                );
            } else {
                eprintln!("lite error[E9001] {message}");
            }
            ExitCode::from(2)
        }
    }
}

fn run(args: &[String], json: bool) -> Result<ExitCode, String> {
    let Some((command, rest)) = args.split_first() else {
        return Err(USAGE.into());
    };
    match command.as_str() {
        "--help" | "-h" if rest.is_empty() => {
            println!("{USAGE}");
            return Ok(ExitCode::SUCCESS);
        }
        "--version" | "-V" if rest.is_empty() => {
            println!("lite {}", env!("CARGO_PKG_VERSION"));
            return Ok(ExitCode::SUCCESS);
        }
        "check" | "api" | "build" => (),
        _ => return Err(USAGE.into()),
    }
    let mut file = None;
    let mut no_gc = false;
    let mut instrumented = false;
    for arg in rest {
        match arg.as_str() {
            "--json" => (),
            "--no-gc" => no_gc = true,
            "--test-runtime" if command == "build" => instrumented = true,
            name if !name.starts_with('-') && file.is_none() => file = Some(name),
            _ => return Err(format!("无效参数 {arg}\n{USAGE}")),
        }
    }
    let file = file.ok_or(USAGE)?;
    let path = Path::new(file);
    if path.extension().is_none_or(|ext| ext != "lite") {
        return Err("需要单个 .lite 源文件".into());
    }
    let bytes = fs::read(path).map_err(|e| format!("无法读取 {file}，{e}"))?;
    let fail = |diagnostics: &[Diagnostic]| {
        if json {
            println!("{}", report::errors(file, diagnostics));
        } else {
            eprint!("{}", report::text(file, &bytes, diagnostics));
        }
        Ok(ExitCode::FAILURE)
    };
    let source = match std::str::from_utf8(&bytes) {
        Ok(s) => s,
        Err(e) => {
            let start = e.valid_up_to();
            let end = e.error_len().map_or(bytes.len(), |n| start + n);
            return fail(&[Diagnostic::new(
                "E0000",
                Span::new(start, end),
                "源码包含无效的 UTF-8 字节",
            )]);
        }
    };
    let checked = match lite::check(source, no_gc) {
        Ok(checked) => checked,
        Err(errors) => return fail(&errors),
    };
    let deps = &checked.deps;
    let gc = deps.requires_gc("Main");
    if command == "api" {
        println!("{}", report::api(file, &checked.program, deps));
        return Ok(ExitCode::SUCCESS);
    }
    let output = if command == "build" {
        let ir = lite::codegen::emit(
            &checked.program,
            &checked.facts,
            &deps.reachable,
            source,
            instrumented,
        )?;
        Some(native::build(path, &ir, gc, instrumented)?)
    } else {
        None
    };
    if json {
        let mut result = report::status(file, deps);
        if let Some(exe) = output {
            result["output"] = json!(exe);
        }
        println!("{result}");
    } else {
        let mode = if gc { "GC" } else { "no GC" };
        match output {
            Some(exe) => println!("{} ({mode})", exe.display()),
            None => println!("{file} OK ({mode})"),
        }
    }
    Ok(ExitCode::SUCCESS)
}
