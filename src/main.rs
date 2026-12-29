mod build;
mod changes;
mod cli;
mod dispatch;
mod fix;
mod impact;
mod native;
mod rename;
mod toolchain;

use lite::{ProjectError, report};
use serde_json::json;
use std::{env, path::Path, process::ExitCode};

const USAGE: &str = "lite check FILE.lite [--no-gc] [--json]
lite api   FILE.lite|std.io|std.ascii|std.identity|std.env|std.fs|std.path|std.binary|std.process [--no-gc] [--json]
lite build FILE.lite [--no-gc] [--json] [--test-runtime] [--backend seed|selfhost]
lite build --project lite.toml (--target NAME | --all-targets) [--jobs N] [--plan] [--why] [--timings]
           [--platform windows-x64] [--profile dev|release] [--optimize fast-build|speed|size]
           [--debug lines|none] [--emit mir|llvm-ir|obj] [--linker msvc|lld] [--locked] [--reproducible] [--no-cache]
lite toolchain show|lock [--project lite.toml] [--json]
lite mir FILE.lite --offset BYTE --why --json [--max-bytes N] [--cursor TOKEN]
lite verify --mir | --diff --case NAME | --random --seed N | --replay DIR | --reduce DIR
lite verify --repro|--bootstrap [--stage lexer] --project lite.toml --locked
lite fix   FILE.lite [--no-gc] [--json] [--apply]

也可用 --project lite.toml (--target NAME | --all-targets) 替代文件入口。selfhost 只构建单个目标。
查询命令 definition references symbols deps implementations resolve context impact rename
定位使用 --symbol QUALIFIED 或 --file PATH --offset BYTE
type            --offset BYTE 或 --span START..END，可用 --why 查看依据
ownership       --offset BYTE 或 --span START..END，查看读写、借用和移交路径
explain         错误码，或文件与 --diagnostic REF
symbols         按 --name NAME 筛选
context         --intent inspect|change-signature|rename|extend|fix  --level summary|direct|expanded
impact          可用 --patch FILE.json 只读对比候选 ChangeSet
rename          --to NAME 预览，应用需要完整目标覆盖
分页            --max-bytes N  --cursor TOKEN
--apply         复查后写入。rename 还需 --plan-id ID，公开函数另需 --allow-public
--no-gc         拒绝从 Main 或库的公开入口可达的追踪式 GC 依赖
--json          输出 JSON，api 默认启用。原命令保留 v1，可用 --json-version 2
                type、ownership、explain 和 context --intent fix 默认采用 v2
--test-runtime  仅用于验收，强制回收并向 stderr 报告分配与存活计数";

fn main() -> ExitCode {
    let args = env::args().skip(1).collect::<Vec<_>>();
    let json = args.iter().any(|s| s == "--json") || args.first().is_some_and(|s| s == "api");
    // Nested block expressions can exhaust the Windows main stack in an
    // unoptimized build before the parser reaches its depth limit.
    let result = if cfg!(all(windows, debug_assertions)) {
        std::thread::Builder::new()
            .stack_size(4 * 1024 * 1024)
            .spawn(move || run(&args, json))
            .map_err(|e| format!("无法启动编译线程，{e}"))
            .and_then(|worker| {
                worker
                    .join()
                    .unwrap_or_else(|p| std::panic::resume_unwind(p))
            })
    } else {
        run(&args, json)
    };
    match result {
        Ok(code) => code,
        Err(message) => {
            if json {
                println!(
                    "{}",
                    json!({
                        "version":1, "ok": false, "diagnostics":[{
                            "code":"E9001", "severity":"error", "message":message,
                            "primary": lite::workspace::Snapshot::manifest_location(&message), "related":[], "suggestions":[]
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
    if dispatch::handles(command, rest) {
        return dispatch::run(command, rest, json);
    }
    match command.as_str() {
        "--help" | "-h" if rest.is_empty() => {
            println!("{USAGE}");
            return Ok(ExitCode::SUCCESS);
        }
        "--version" | "-V" if rest.is_empty() => {
            println!("lite {}", env!("CARGO_PKG_VERSION"));
            return Ok(ExitCode::SUCCESS);
        }
        "check" | "api" | "build" | "fix" => {
            if rest
                .iter()
                .any(|s| s == "--project" || s == "--json-version")
            {
                return cli::run(command, rest, json);
            }
        }
        "definition" | "references" | "symbols" | "deps" | "implementations" | "resolve"
        | "context" | "impact" | "rename" | "type" | "ownership" | "explain" => {
            return cli::run(command, rest, json);
        }
        _ => return Err(USAGE.into()),
    }
    let mut file = None;
    let mut no_gc = false;
    let mut instrumented = false;
    let mut apply = false;
    for arg in rest {
        match arg.as_str() {
            "--json" => (),
            "--no-gc" => no_gc = true,
            "--test-runtime" if command == "build" => instrumented = true,
            "--apply" if command == "fix" => apply = true,
            name if !name.starts_with('-') && file.is_none() => file = Some(name),
            _ => return Err(format!("无效参数 {arg}\n{USAGE}")),
        }
    }
    let file = file.ok_or(USAGE)?;
    if command == "fix" {
        return fix::run(file, no_gc, apply, json);
    }
    let api = command == "api";
    let checked = match lite::check_project(file, api, no_gc) {
        Ok(checked) => checked,
        Err(ProjectError::Tool(message)) => return Err(message),
        Err(ProjectError::Source(sources, mut diagnostics)) => {
            fix::classify(&mut diagnostics);
            if json {
                println!("{}", report::project_errors(&sources, &mut diagnostics));
            } else {
                eprint!("{}", report::project_text(&sources, &mut diagnostics));
            }
            return Ok(ExitCode::FAILURE);
        }
    };
    if api {
        println!("{}", report::project_api(&checked));
        return Ok(ExitCode::SUCCESS);
    }
    let deps = &checked.deps;
    let gc = deps.requires_gc("Main");
    let output = if command == "build" {
        let io = checked.native.link_io();
        let program = &checked.native;
        let ir = lite::codegen::emit_project(
            &program.program,
            &program.facts,
            &program.reachable,
            &checked.sources,
            instrumented,
            io,
        )?;
        let lists = ir.contains("@lite_list_");
        let path = Path::new(file);
        let instances = program.manifest(&checked.sources).to_string();
        let exe = native::build_with_instances(path, &ir, gc, instrumented, io, lists, &instances)?;
        Some(exe)
    } else {
        None
    };
    if json {
        let mut result = report::project_status(&checked);
        if let Some(exe) = output {
            result["instances"] = checked.native.manifest(&checked.sources);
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
