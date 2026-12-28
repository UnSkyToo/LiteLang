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
        || f.params.iter().any(|p| p.mode != Mode::Read)
    {
        return None;
    }
    let path = || Ty::Named("std$path$Path".into());
    let path_error = Some("std$path$PathError");
    let fs_error = Some("std$fs$FsError");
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
        _ => return None,
    };
    (f.ret.ty == ret
        && f.throws.as_ref().map(|t| &t.ty) == err.map(|key| Ty::Named(key.into())).as_ref()
        && f.params.iter().map(|p| &p.ty.ty).eq(&args))
    .then_some(name)
}

pub fn effect(key: &str) -> Option<&'static str> {
    match key {
        "std$env$RawCurrentDirectory" => Some("env.cwd"),
        "std$fs$RawReadDir" => Some("fs.list"),
        "std$fs$RawReadBytes"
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
"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_signatures_match_the_llvm_declarations() {
        let checked =
            crate::check("import std.fs; import std.env; int Main(){return 0;}", true).unwrap();
        assert!(checked.deps.effects("Main").is_empty());
        let mut remaining = declarations().lines().collect::<Vec<_>>();
        for f in &checked.program.functions {
            if !f.external || f.name.text.starts_with("std$io$") {
                continue;
            }
            let symbol = binding(f).unwrap();
            let (ret, extra) = if f.throws.is_some() {
                ("i32", 2)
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
            changed.ret.ty = Ty::Void;
            assert_eq!(binding(&changed), None);
            if f.throws.is_some() {
                changed = f.clone();
                changed.throws = None;
                assert_eq!(binding(&changed), None);
            }
            if !f.params.is_empty() {
                changed = f.clone();
                changed.params[0].mode = Mode::Mut;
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
