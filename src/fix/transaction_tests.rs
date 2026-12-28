use super::*;

struct Case(PathBuf);

impl Case {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let parent = std::env::current_exe().unwrap();
        loop {
            let n = NEXT.fetch_add(1, Ordering::Relaxed);
            let path = parent.with_file_name(format!("事务-{}-{n}", std::process::id()));
            match fs::create_dir(&path) {
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                result => result.unwrap(),
            }
            let case = Self(path.canonicalize().unwrap());
            for name in ["main.lite", "helper.lite", "dep.lite"] {
                fs::write(case.0.join(name), name).unwrap();
            }
            return case;
        }
    }

    fn inputs(&self) -> Vec<Input> {
        ["main.lite", "helper.lite", "dep.lite"]
            .map(|name| {
                let mut input = Input::capture(&self.0, name).unwrap();
                if name != "dep.lite" {
                    input.updated = Some(format!("<{name}>").into_bytes());
                }
                input
            })
            .into()
    }

    fn expect(&self, a: &str, b: &str, dep: &str, backups: usize) {
        for (file, expected) in [("main.lite", a), ("helper.lite", b), ("dep.lite", dep)] {
            assert_eq!(fs::read(self.0.join(file)).unwrap(), expected.as_bytes());
        }
        assert_eq!(fs::read_dir(&self.0).unwrap().count(), 3 + backups);
    }
}

impl Drop for Case {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

#[test]
fn success_updates_only_selected_files() {
    let dir = Case::new();
    let mut inputs = dir.inputs();
    commit(&mut inputs, &mut |_| Ok(())).unwrap();
    dir.expect("<main.lite>", "<helper.lite>", "dep.lite", 0);
    assert_eq!(inputs[0].status, "applied");
    assert_eq!(inputs[2].status, "unchanged");
}

#[test]
fn concurrent_dependency_update_aborts_the_batch() {
    for step in [Step::Snapshot, Step::Replaced(0), Step::FinalCheck] {
        let dir = Case::new();
        let mut inputs = dir.inputs();
        let error = commit(&mut inputs, &mut |at| {
            if at == step {
                fs::write(dir.0.join("dep.lite"), "external")?;
            }
            Ok(())
        })
        .unwrap_err();
        assert!(error.contains("dep.lite"));
        dir.expect("main.lite", "helper.lite", "external", 0);
    }
}

#[test]
fn changed_target_before_write_survives_rollback() {
    let dir = Case::new();
    let mut inputs = dir.inputs();
    commit(&mut inputs, &mut |step| {
        if step == Step::Replaced(0) {
            fs::write(dir.0.join("helper.lite"), "external")?;
        }
        Ok(())
    })
    .unwrap_err();
    dir.expect("main.lite", "external", "dep.lite", 0);
    assert_eq!(inputs[0].status, "rolled_back");
    assert_eq!(inputs[1].status, "failed");
}

#[test]
fn same_bytes_at_a_different_file_identity_are_stale() {
    let dir = Case::new();
    let mut inputs = dir.inputs();
    let file = dir.0.join("main.lite");
    fs::rename(&file, dir.0.join("previous")).unwrap();
    fs::write(&file, "main.lite").unwrap();
    commit(&mut inputs, &mut |_| Ok(())).unwrap_err();
    assert_eq!(inputs[0].status, "failed");
    assert_eq!(fs::read(&file).unwrap(), b"main.lite");
}

#[test]
fn links_and_paths_outside_the_project_are_rejected() {
    let dir = Case::new();
    let mut inputs = dir.inputs();
    for name in [
        "../main.lite",
        r"..\main.lite",
        "main.lite:alt.lite",
        "std.io",
        "main.exe",
    ] {
        assert!(Input::capture(&dir.0, name).is_err());
    }
    fs::hard_link(dir.0.join("main.lite"), dir.0.join("other.lite")).unwrap();
    assert!(Input::capture(&dir.0, "other.lite").is_err());
    commit(&mut inputs, &mut |_| Ok(())).unwrap_err();
    assert_eq!(fs::read(dir.0.join("other.lite")).unwrap(), b"main.lite");
}

#[test]
fn external_change_after_write_is_retained_with_a_recoverable_backup() {
    for step in [Step::Replaced(0), Step::FinalCheck] {
        let dir = Case::new();
        let mut inputs = dir.inputs();
        commit(&mut inputs, &mut |at| {
            if at == step {
                fs::write(dir.0.join("main.lite"), "external")?;
            }
            Ok(())
        })
        .unwrap_err();
        dir.expect("external", "helper.lite", "dep.lite", 1);
        assert_eq!(inputs[0].status, "rollback_failed");
        assert_eq!(
            fs::read(inputs[0].backup.as_ref().unwrap()).unwrap(),
            b"main.lite"
        );
    }
}

#[test]
fn faults_before_during_and_after_write_restore_the_originals() {
    for step in [
        Step::Snapshot,
        Step::Writing(0),
        Step::Readback(0),
        Step::Replaced(0),
        Step::Writing(1),
        Step::Readback(1),
        Step::FinalCheck,
    ] {
        let dir = Case::new();
        let mut inputs = dir.inputs();
        commit(&mut inputs, &mut |at| {
            if at == step {
                return Err(io::Error::other("injected failure"));
            }
            Ok(())
        })
        .unwrap_err();
        dir.expect("main.lite", "helper.lite", "dep.lite", 0);
    }
}

#[test]
fn link_added_between_files_blocks_the_next_write() {
    let dir = Case::new();
    let mut inputs = dir.inputs();
    let link = dir.0.join("other.lite");
    commit(&mut inputs, &mut |step| {
        if step == Step::Replaced(0) {
            fs::hard_link(dir.0.join("helper.lite"), &link)?;
        }
        Ok(())
    })
    .unwrap_err();
    assert_eq!(inputs[0].status, "rolled_back");
    assert_eq!(inputs[1].status, "failed");
    assert_eq!(fs::read(&link).unwrap(), b"helper.lite");
    assert_eq!(fs::read(dir.0.join("main.lite")).unwrap(), b"main.lite");
}

#[test]
fn later_link_prevents_rollback_through_an_alias_and_preserves_the_backup() {
    let dir = Case::new();
    let mut inputs = dir.inputs();
    let link = dir.0.join("external.lite");
    let error = commit(&mut inputs, &mut |step| {
        if step == Step::FinalCheck {
            fs::hard_link(dir.0.join("main.lite"), &link)?;
            fs::write(&link, "external")?;
        }
        Ok(())
    })
    .unwrap_err();
    assert!(
        error.contains("main.lite") && error.contains(".bak"),
        "{error}"
    );
    assert_eq!(fs::read(&link).unwrap(), b"external");
    assert_eq!(inputs[0].status, "rollback_failed");
    assert_eq!(inputs[1].status, "rolled_back");
    assert_eq!(
        fs::read(inputs[0].backup.as_ref().unwrap()).unwrap(),
        b"main.lite"
    );
}

#[cfg(windows)]
#[test]
fn write_and_readback_deny_other_writers_and_replacements() {
    let dir = Case::new();
    let mut inputs = dir.inputs();
    let source = dir.0.join("main.lite");
    let mut tested = 0;
    commit(&mut inputs, &mut |step| {
        if matches!(step, Step::Writing(0) | Step::Readback(0)) {
            assert!(OpenOptions::new().write(true).open(&source).is_err());
            assert!(fs::rename(&source, dir.0.join("moved")).is_err());
            tested += 1;
        }
        Ok(())
    })
    .unwrap();
    assert_eq!(tested, 2);
    dir.expect("<main.lite>", "<helper.lite>", "dep.lite", 0);
}

#[test]
fn failed_rollback_keeps_only_the_necessary_backup_and_reports_the_file() {
    let dir = Case::new();
    let mut inputs = dir.inputs();
    let error = commit(&mut inputs, &mut |at| {
        if matches!(at, Step::Writing(1) | Step::Rollback(0)) {
            return Err(io::Error::other("disk full"));
        }
        Ok(())
    })
    .unwrap_err();
    assert!(error.contains("main.lite"));
    dir.expect("<main.lite>", "helper.lite", "dep.lite", 1);
    assert_eq!(inputs[0].status, "rollback_failed");
    assert_eq!(
        fs::read(inputs[0].backup.as_ref().unwrap()).unwrap(),
        b"main.lite"
    );
    assert_eq!(inputs[1].status, "rolled_back");
}
