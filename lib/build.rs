use std::{
    env, fs,
    path::{Path, PathBuf},
};

fn collect(dir: &Path, names: &mut Vec<String>) {
    for entry in fs::read_dir(dir).expect("read standard library") {
        let entry = entry.unwrap();
        let path = entry.path();
        let kind = entry.file_type().unwrap();
        if kind.is_dir() {
            collect(&path, names);
        } else if kind.is_file() && path.extension().is_some_and(|e| e == "dx") {
            names.push(
                path.strip_prefix(".")
                    .unwrap()
                    .with_extension("")
                    .to_str()
                    .unwrap()
                    .replace(std::path::MAIN_SEPARATOR, "/"),
            );
        }
    }
}

// Embed a deterministic snapshot for standalone distribution. Library
// authors can use --std-dir with an existing binary while editing .dx files.
fn main() {
    use std::fmt::Write;
    println!("cargo:rerun-if-changed=.");
    let mut names = Vec::new();
    collect(Path::new("."), &mut names);
    names.sort();
    let mut code = String::from("pub fn bundled(name:&str)->Option<&'static str> {match name {\n");
    for name in &names {
        let file = format!("/{name}.dx");
        let name = name.replace('/', "::");
        writeln!(
            code,
            "{name:?} => Some(include_str!(concat!(env!(\"CARGO_MANIFEST_DIR\"), {file:?}))),"
        )
        .unwrap();
    }
    code.push_str("_ => None,\n}}\n");
    let modules: Vec<_> = names.iter().map(|name| name.replace('/', "::")).collect();
    writeln!(code, "pub const MODULES: &[&str] = &{modules:?};").unwrap();
    fs::write(
        PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("stdlib.rs"),
        code,
    )
    .unwrap();
}
