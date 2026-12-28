use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicUsize, Ordering};

pub fn example(name: &str) -> String {
    fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("examples/{name}.lite")))
        .unwrap()
        .replace("\r\n", "\n")
}

pub struct Case {
    pub dir: PathBuf,
    pub name: String,
}

impl Case {
    pub fn new(name: &str, source: &str) -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        // Keep fixtures and native outputs inside the selected Cargo target directory.
        let root = Path::new(env!("CARGO_BIN_EXE_lite"))
            .parent()
            .unwrap()
            .join("test");
        fs::create_dir_all(&root).unwrap();
        // Never reuse artifacts, including after a failed test or PID reuse.
        let dir = loop {
            let id = NEXT.fetch_add(1, Ordering::Relaxed);
            let dir = root.join(format!("cli-{}-{id}-{name}", std::process::id()));
            match fs::create_dir(&dir) {
                Ok(()) => break dir,
                Err(e) if e.kind() == ErrorKind::AlreadyExists => continue,
                Err(e) => panic!("cannot create {}: {e}", dir.display()),
            }
        };
        fs::write(dir.join(format!("{name}.lite")), source).unwrap();
        Self {
            dir,
            name: name.into(),
        }
    }

    pub fn command(&self, verb: &str) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_lite"));
        command
            .current_dir(&self.dir)
            .arg(verb)
            .arg(format!("{}.lite", self.name));
        command
    }
}

impl Drop for Case {
    fn drop(&mut self) {
        if std::thread::panicking() {
            eprintln!("kept failing case in {}", self.dir.display());
        } else {
            fs::remove_dir_all(&self.dir).unwrap();
        }
    }
}

pub fn run(command: &mut Command, expected: i32) -> Output {
    let output = command
        .output()
        .unwrap_or_else(|e| panic!("{command:?}: {e}"));
    assert_eq!(
        output.status.code(),
        Some(expected),
        "{command:?}\n{output:?}"
    );
    output
}
