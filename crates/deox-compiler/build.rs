use std::{env, fs, path::PathBuf};

// Embed a deterministic snapshot for standalone distribution. Library
// authors can use --std-dir with an existing binary while editing .dx files.
fn main() {
    use std::fmt::Write;
    println!("cargo:rerun-if-changed=../../lib");
    let mut names = Vec::new();
    for entry in fs::read_dir("../../lib").expect("read standard library") {
        let path = entry.unwrap().path();
        if path.extension().is_some_and(|e| e == "dx") && path.is_file() {
            names.push(path.file_stem().unwrap().to_str().unwrap().to_owned());
        }
    }
    names.sort();
    let mut code = String::from("fn bundled(name:&str)->Option<&'static str> {match name {\n");
    for name in names {
        let file = format!("/../../lib/{name}.dx");
        writeln!(
            code,
            "{name:?} => Some(include_str!(concat!(env!(\"CARGO_MANIFEST_DIR\"), {file:?}))),"
        )
        .unwrap();
    }
    code.push_str("_ => None,\n}}\n");
    fs::write(
        PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("stdlib.rs"),
        code,
    )
    .unwrap();
}
