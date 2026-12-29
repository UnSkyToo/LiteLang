//! Test substitute for opt, llc and link. Even --version is observable.
fn main() {
    let path = std::env::current_exe().unwrap().with_extension("invoked");
    std::fs::write(path, format!("{:?}", std::env::args_os())).unwrap();
    std::process::exit(97);
}
