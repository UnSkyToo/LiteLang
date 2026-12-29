use super::*;
use lite::workspace::{BuildConfig, BuildOptions, Request};
use std::collections::BTreeSet;

pub(super) struct Options {
    pub request: Request,
    pub config: BuildConfig,
    pub jobs: usize,
    pub emit: String,
    pub linker: String,
    pub probe: bool,
    pub debug: bool,
    pub repro: bool,
    pub locked: bool,
    pub cache: bool,
    pub capacity: u64,
    pub plan: bool,
    pub why: bool,
    pub timings: bool,
    pub budget: Option<usize>,
    pub cursor: Option<String>,
}

fn number(name: &str, s: &str) -> Result<u64, String> {
    if s.bytes().all(|b| b.is_ascii_digit())
        && let Ok(n) = s.parse()
    {
        return Ok(n);
    }
    Err(format!("{name} 需要非负整数"))
}

impl Options {
    pub fn parse(args: &[String]) -> Result<(Self, Snapshot), String> {
        let mut seen = BTreeSet::new();
        let mut it = args.iter();
        let mut request = Request::default();
        let (mut platform, mut profile, mut optimize) = (None, None, None);
        let (mut emit, mut linker, mut debug) = ("exe", "msvc", false);
        let mut jobs = 1;
        let mut capacity = 1024 * 1024 * 1024;
        let mut budget = None;
        let mut cursor = None;
        while let Some(arg) = it.next() {
            let name = arg.as_str();
            if name.starts_with('-') && !seen.insert(name) {
                return Err(format!("重复参数 {name}"));
            }
            let mut value = || {
                it.next()
                    .map(String::as_str)
                    .filter(|s| !s.is_empty() && !s.starts_with('-'))
                    .ok_or_else(|| format!("{name} 缺少值"))
            };
            match name {
                "--project" if request.entry.is_empty() => {
                    request.project = true;
                    request.entry = value()?.into()
                }
                "--target" => request.target = Some(value()?.into()),
                "--all-targets" => request.all = true,
                "--no-gc" => request.no_gc = true,
                "--platform" => platform = Some(value()?),
                "--profile" => profile = Some(value()?),
                "--optimize" => optimize = Some(value()?),
                "--debug" => {
                    debug = match value()? {
                        "none" => false,
                        "lines" => true,
                        _ => return Err("--debug 需要 none 或 lines".into()),
                    }
                }
                "--linker" => {
                    linker = value()?;
                    if !matches!(linker, "msvc" | "lld") {
                        return Err("--linker 需要 msvc 或 lld".into());
                    }
                }
                "--emit" => {
                    emit = value()?;
                    if !matches!(emit, "llvm-ir" | "obj") {
                        return Err(
                            "seed 的 --emit 只接受 llvm-ir 或 obj，mir 需要 --backend selfhost"
                                .into(),
                        );
                    }
                }
                "--jobs" => {
                    jobs = number(name, value()?)? as usize;
                    if jobs == 0 {
                        return Err("--jobs 需要正整数".into());
                    }
                }
                "--cache-bytes" => capacity = number(name, value()?)?,
                "--max-bytes" => budget = Some(number(name, value()?)? as usize),
                "--cursor" => cursor = Some(value()?.into()),
                "--json-version" => {
                    if value()? != "2" {
                        return Err("新构建请求需要 JSON v2".into());
                    }
                }
                "--plan" | "--why" | "--timings" | "--json" | "--test-runtime"
                | "--reproducible" | "--no-cache" | "--locked" => (),
                s if !s.is_empty() && !s.starts_with('-') && request.entry.is_empty() => {
                    request.entry = s.into()
                }
                _ => return Err(format!("未知或冲突的构建参数 {name}")),
            }
        }
        if request.entry.is_empty() {
            return Err("需要 FILE.lite 或 --project 清单".into());
        }
        let plan = seen.contains("--plan");
        if (budget.is_some() || cursor.is_some()) && !plan {
            return Err("分页仅用于 --plan，避免重复执行构建".into());
        }
        if cursor.is_some() && budget.is_none() {
            return Err("--cursor 需要 --max-bytes".into());
        }
        // Reject invalid explicit values without touching the filesystem.
        BuildOptions::default().resolve(platform, profile, optimize, request.no_gc)?;
        let snapshot = workspace::snapshot(&request, &Overlay::new())?;
        let config =
            snapshot
                .build_options()?
                .resolve(platform, profile, optimize, request.no_gc)?;
        request.no_gc = config.no_gc;
        Ok((
            Self {
                request,
                config,
                jobs,
                emit: emit.into(),
                linker: linker.into(),
                debug,
                plan,
                capacity,
                budget,
                cursor,
                probe: seen.contains("--test-runtime"),
                repro: seen.contains("--reproducible"),
                locked: seen.contains("--locked"),
                cache: !seen.contains("--no-cache"),
                why: seen.contains("--why"),
                timings: seen.contains("--timings"),
            },
            snapshot,
        ))
    }

    pub fn settings(&self) -> Value {
        let c = &self.config;
        let (passes, machine) = match c.optimize.as_str() {
            "fast-build" => ("none", 0),
            "speed" => ("O2", 2),
            "size" => ("Oz", 2),
            _ => ("none", 2),
        };
        json!({"platform":c.platform,"profile":c.profile,"optimize":c.optimize,"module":passes,"machine":machine,
            "cpu":"x86-64","no_gc":c.no_gc,"emit":self.emit,"debug":if self.debug {"lines"}else{"none"},
            "test_runtime":self.probe,"reproducible":self.repro,"linker":self.linker})
    }

    pub fn channel(&self, s: &Snapshot) -> Result<String, String> {
        let entry = Path::new(&self.request.entry)
            .file_name()
            .unwrap()
            .to_str()
            .unwrap();
        let selection = if self.request.all {
            Value::Null
        } else {
            json!(s.selected)
        };
        let id = digest(
            &json!({"entry":entry,"project":self.request.project,"targets":selection,"settings":self.settings()}),
        )?;
        Ok(format!(
            "{}-{}-{}-{}",
            self.config.profile,
            self.config.optimize,
            self.emit,
            &id[..24]
        ))
    }
}
