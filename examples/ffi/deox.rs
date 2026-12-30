use std::{env, path::PathBuf, process::Command};

pub fn compile(source: &str, library: &str) {
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let compiler = env::var_os("DEOX").unwrap_or_else(|| "deox".into());
    let target = env::var("TARGET").unwrap();
    let host = env::var("HOST").unwrap();
    println!("cargo::rerun-if-env-changed=DEOX");
    println!("cargo::rerun-if-env-changed=DEOX_ZIG");
    println!("cargo::rerun-if-changed={source}");
    if std::path::Path::new(&compiler).is_file() {
        println!("cargo::rerun-if-changed={}", compiler.to_string_lossy());
    }
    let release = env::var("OPT_LEVEL").unwrap() != "0";
    let archive = format!("lib{library}.a");
    for (emit, file) in [
        ("--emit=staticlib", archive.as_str()),
        ("--emit=rust", "bindings.rs"),
    ] {
        let mut build = Command::new(&compiler);
        build.args(["build", source]);
        if target != host {
            build.args(["--target", &target]);
        }
        let status = build
            .args([
                emit,
                if release { "-O2" } else { "-O0" },
                "--profile",
                if release { "release" } else { "debug" },
                "-o",
            ])
            .arg(out.join(file))
            .status()
            .expect("set DEOX to the Deox compiler path");
        assert!(status.success(), "deox build failed for {file}");
    }
    println!("cargo::rustc-link-search=native={}", out.display());
    println!("cargo::rustc-link-lib=static={library}");
}
