//! Private Windows bindings. The project loader separately verifies the
//! originating embedded source and rejects methods before granting access.
use crate::ast::{Function, Mode, Ty};

pub fn binding(f: &Function) -> Option<&'static str> {
    if !f.external
        || f.public
        || f.mutable
        || !f.body.is_empty()
        || !f.type_params.is_empty()
        || !f.borrowed.is_empty()
        || !f.constraints.is_empty()
        || !f.error_params.is_empty()
    {
        return None;
    }
    let path = || Ty::Named("std$path$Path".into());
    let path_error = Some("std$path$PathError");
    let fs_error = Some("std$fs$FsError");
    let write = Some("std$fs$WriteError");
    let temp = Some("std$fs$TempError");
    let named = |key: &str| Ty::Named(key.into());
    let writer = || named("std$fs$FileWriter");
    let directory = || named("std$fs$TempDir");
    let first = match f.name.text.as_str() {
        "std$fs$RawWriteUtf8" | "std$fs$RawWriteBytes" => Mode::Mut,
        "std$fs$RawCommit"
        | "std$fs$RawAbort"
        | "std$fs$RawCloseTempDir"
        | "std$fs$RawKeepTempDir"
        | "std$fs$RawUnlock" => Mode::Move,
        _ => Mode::Read,
    };
    if f.params
        .iter()
        .enumerate()
        .any(|(i, p)| p.mode != if i == 0 { first } else { Mode::Read })
    {
        return None;
    }
    let (name, ret, err, args) = match f.name.text.as_str() {
        "std$path$RawParse" => ("lite_fs_parse", path(), path_error, vec![Ty::String]),
        "std$path$RawResolve" => ("lite_fs_resolve", path(), path_error, vec![path(), path()]),
        "std$path$RawJoin" => ("lite_fs_join", path(), path_error, vec![path(), Ty::String]),
        "std$path$RawParent" => ("lite_fs_parent", Ty::String, None, vec![path()]),
        "std$path$RawFileName" => ("lite_fs_file_name", Ty::String, None, vec![path()]),
        "std$env$RawCurrentDirectory" => ("lite_fs_cwd", path(), Some("std$env$EnvError"), vec![]),
        "std$fs$RawReadBytes" => (
            "lite_fs_read_bytes",
            Ty::List(Box::new(Ty::Byte)),
            fs_error,
            vec![path(), Ty::Int],
        ),
        "std$fs$RawReadUtf8" => (
            "lite_fs_read_utf8",
            Ty::String,
            fs_error,
            vec![path(), Ty::Int],
        ),
        "std$fs$RawReadDir" => (
            "lite_fs_read_dir",
            Ty::List(Box::new(Ty::Named("std$fs$DirEntry".into()))),
            fs_error,
            vec![path()],
        ),
        "std$fs$RawIsReparsePoint" => {
            ("lite_fs_is_reparse_point", Ty::Bool, fs_error, vec![path()])
        }
        "std$fs$RawFileIdentity" => ("lite_fs_file_identity", Ty::String, fs_error, vec![path()]),
        "std$fs$RawReadPrefix" => (
            "lite_fs_read_prefix",
            Ty::List(Box::new(Ty::Byte)),
            fs_error,
            vec![path(), Ty::Int],
        ),
        "std$fs$RawFileDigest" => ("lite_fs_file_digest", Ty::String, fs_error, vec![path()]),
        "std$fs$RawTextDigest" => (
            "lite_fs_text_digest",
            Ty::String,
            fs_error,
            vec![Ty::String],
        ),
        "std$fs$RawGeneration" => ("lite_fs_generation", Ty::String, fs_error, vec![path()]),
        "std$fs$RawEnsureDirectory" => ("lite_fs_ensure_directory", Ty::Void, write, vec![path()]),
        "std$fs$RawBeginWrite" => (
            "lite_fs_begin_write",
            writer(),
            write,
            vec![path(), named("std$fs$WriteMode")],
        ),
        "std$fs$RawWriteUtf8" => (
            "lite_fs_write_utf8",
            Ty::Void,
            write,
            vec![writer(), Ty::String],
        ),
        "std$fs$RawWriteBytes" => (
            "lite_fs_write_bytes",
            Ty::Void,
            write,
            vec![writer(), Ty::ListView(Box::new(Ty::Byte))],
        ),
        "std$fs$RawCommit" => ("lite_fs_commit", Ty::Void, write, vec![writer()]),
        "std$fs$RawAbort" => ("lite_fs_abort", Ty::Void, write, vec![writer()]),
        "std$fs$RawCreateTempDirIn" => (
            "lite_fs_create_temp_dir_in",
            directory(),
            temp,
            vec![path(), Ty::String],
        ),
        "std$fs$RawTempPath" => ("lite_fs_temp_path", path(), None, vec![directory()]),
        "std$fs$RawCloseTempDir" => ("lite_fs_close_temp_dir", Ty::Void, temp, vec![directory()]),
        "std$fs$RawKeepTempDir" => ("lite_fs_keep_temp_dir", path(), temp, vec![directory()]),
        "std$fs$RawLock" => (
            "lite_fs_lock",
            named("std$fs$FileLock"),
            write,
            vec![path()],
        ),
        "std$fs$RawUnlock" => (
            "lite_fs_unlock",
            Ty::Void,
            write,
            vec![named("std$fs$FileLock")],
        ),
        "std$env$RawExecutablePath" => (
            "lite_env_executable_path",
            path(),
            Some("std$env$EnvError"),
            vec![],
        ),
        "std$env$RawGet" => (
            "lite_env_get",
            named("std$env$EnvValue"),
            Some("std$env$EnvError"),
            vec![Ty::String],
        ),
        "std$process$RawRun" => (
            "lite_process_run",
            named("std$process$RunResult"),
            Some("std$process$ProcessError"),
            vec![named("std$process$RunSpec")],
        ),
        _ => return None,
    };
    (f.ret.ty == ret
        && f.throws.as_ref().map(|t| &t.ty) == err.map(|key| Ty::Named(key.into())).as_ref()
        && f.params.iter().map(|p| &p.ty.ty).eq(&args))
    .then_some(name)
}

pub fn resource_drop(name: &str) -> Option<&'static str> {
    match name {
        "std$fs$FileWriter" => Some("lite_fs_drop_writer"),
        "std$fs$TempDir" => Some("lite_fs_drop_temp_dir"),
        "std$fs$FileLock" => Some("lite_fs_drop_lock"),
        _ => None,
    }
}

pub fn effect(key: &str) -> Option<&'static str> {
    match key {
        "std$env$RawCurrentDirectory" => Some("env.cwd"),
        "std$env$RawExecutablePath" | "std$env$RawGet" => Some("env.read"),
        "std$process$RawRun" => Some("process.run"),
        "std$fs$RawEnsureDirectory"
        | "std$fs$RawBeginWrite"
        | "std$fs$RawWriteUtf8"
        | "std$fs$RawWriteBytes"
        | "std$fs$RawCreateTempDirIn"
        | "std$fs$RawLock"
        | "std$fs$RawUnlock" => Some("fs.write"),
        "std$fs$RawCommit" => Some("fs.publish"),
        "std$fs$RawAbort" | "std$fs$RawCloseTempDir" => Some("fs.remove"),
        "std$fs$RawReadDir" => Some("fs.list"),
        "std$fs$RawReadBytes"
        | "std$fs$RawReadPrefix"
        | "std$fs$RawFileDigest"
        | "std$fs$RawGeneration"
        | "std$fs$RawReadUtf8"
        | "std$fs$RawIsReparsePoint"
        | "std$fs$RawFileIdentity" => Some("fs.read"),
        _ => None,
    }
}

pub fn declarations() -> &'static str {
    "declare i32 @lite_fs_parse(ptr, ptr, ptr)
declare i32 @lite_fs_resolve(ptr, ptr, ptr, ptr)
declare i32 @lite_fs_join(ptr, ptr, ptr, ptr)
declare ptr @lite_fs_parent(ptr)
declare ptr @lite_fs_file_name(ptr)
declare i32 @lite_fs_cwd(ptr, ptr)
declare i32 @lite_fs_read_bytes(ptr, ptr, ptr, ptr)
declare i32 @lite_fs_read_utf8(ptr, ptr, ptr, ptr)
declare i32 @lite_fs_read_dir(ptr, ptr, ptr)
declare i32 @lite_fs_is_reparse_point(ptr, ptr, ptr)
declare i32 @lite_fs_file_identity(ptr, ptr, ptr)
declare i32 @lite_fs_read_prefix(ptr, ptr, ptr, ptr)
declare i32 @lite_fs_file_digest(ptr, ptr, ptr)
declare i32 @lite_fs_text_digest(ptr, ptr, ptr)
declare i32 @lite_fs_generation(ptr, ptr, ptr)
declare i32 @lite_fs_ensure_directory(ptr, ptr)
declare i32 @lite_fs_begin_write(ptr, ptr, ptr, ptr)
declare i32 @lite_fs_write_utf8(ptr, ptr, ptr)
declare i32 @lite_fs_write_bytes(ptr, ptr, ptr)
declare i32 @lite_fs_commit(ptr, ptr)
declare i32 @lite_fs_abort(ptr, ptr)
declare i32 @lite_fs_create_temp_dir_in(ptr, ptr, ptr, ptr)
declare void @lite_fs_temp_path(ptr, ptr)
declare i32 @lite_fs_close_temp_dir(ptr, ptr)
declare i32 @lite_fs_keep_temp_dir(ptr, ptr, ptr)
declare i32 @lite_fs_lock(ptr, ptr, ptr)
declare i32 @lite_fs_unlock(ptr, ptr)
declare void @lite_fs_drop_writer(ptr)
declare void @lite_fs_drop_temp_dir(ptr)
declare void @lite_fs_drop_lock(ptr)
declare i32 @lite_env_executable_path(ptr, ptr)
declare i32 @lite_env_get(ptr, ptr, ptr)
declare i32 @lite_process_run(ptr, ptr, ptr)
"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_signatures_match_the_llvm_declarations() {
        let checked =
            crate::check("import std.fs; import std.env; import std.process; import std.binary; int Main(){return 0;}", true).unwrap();
        assert!(checked.deps.effects("Main").is_empty());
        let mut remaining = declarations().lines().collect::<Vec<_>>();
        for ty in &checked.program.types {
            if let Some(drop) = resource_drop(&ty.name.text) {
                assert!(ty.unique);
                assert_eq!(ty.fields.len(), 1);
                assert_eq!(ty.fields[0].ty.ty, Ty::Builder);
                let line = format!("declare void @{drop}(ptr)");
                let index = remaining.iter().position(|s| *s == line).expect(&line);
                remaining.swap_remove(index);
            }
        }
        for f in &checked.program.functions {
            if !f.external || f.name.text.starts_with("std$io$") {
                continue;
            }
            let symbol = binding(f).unwrap();
            let (ret, extra) = if f.throws.is_some() {
                ("i32", 1 + usize::from(f.ret.ty != Ty::Void))
            } else if matches!(f.ret.ty, Ty::Named(_)) {
                ("void", 1)
            } else {
                ("ptr", 0)
            };
            let args = vec!["ptr"; f.params.len() + extra].join(", ");
            let line = format!("declare {ret} @{symbol}({args})");
            let index = remaining.iter().position(|s| *s == line).expect(&line);
            remaining.swap_remove(index);
            let mut changed = f.clone();
            changed.public = true;
            assert_eq!(binding(&changed), None);
            changed = f.clone();
            changed.ret.ty = Ty::Bool;
            if f.ret.ty == Ty::Bool {
                changed.ret.ty = Ty::Void;
            }
            assert_eq!(binding(&changed), None);
            if f.throws.is_some() {
                changed = f.clone();
                changed.throws = None;
                assert_eq!(binding(&changed), None);
            }
            if !f.params.is_empty() {
                changed = f.clone();
                changed.params[0].mode = if f.params[0].mode == Mode::Read {
                    Mode::Mut
                } else {
                    Mode::Read
                };
                assert_eq!(binding(&changed), None);
                changed = f.clone();
                changed.params[0].ty.ty = Ty::Bool;
                assert_eq!(binding(&changed), None);
            }
        }
        assert!(remaining.is_empty(), "{remaining:?}");
    }

    #[test]
    fn effects_follow_calls_and_raw_functions_stay_private() {
        let checked = crate::check(
            "import std.fs; import std.env; import std.path; int Main(List<string> args){return args.Count;}",
            true,
        ).unwrap();
        assert_eq!(checked.deps.effects("Main"), ["env.args"]);
        assert!(checked.deps.effects("std$path$Resolve").is_empty());
        assert_eq!(
            checked.deps.effects("std$env$CurrentDirectory"),
            ["env.cwd"]
        );
        assert_eq!(checked.deps.effects("std$fs$ReadDir"), ["fs.list"]);
        for function in ["ReadBytes", "ReadUtf8", "FileIdentity", "IsReparsePoint"] {
            assert_eq!(
                checked.deps.effects(&format!("std$fs${function}")),
                ["fs.read"]
            );
        }
        for source in [
            "import std.path; string RawParent(path.Path value); int Main(){return 0;}",
            "import std.path; string Leak(path.Path value){return path.RawParent(value);} int Main(){return 0;}",
        ] {
            let errors = crate::check(source, true).unwrap_err();
            assert!(errors.iter().any(|d| d.code == "E0604"), "{errors:?}");
        }
    }
}
