use std::{env, path::PathBuf, process::Command};

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    if env::var_os("CARGO_FEATURE_DEV_HOST").is_some() {
        return;
    }
    for key in ["DEOX", "DEOX_APP", "DEOX_PLICO_WATCH"] {
        println!("cargo:rerun-if-env-changed={key}");
    }
    let deox = PathBuf::from(env::var_os("DEOX").unwrap_or_else(|| "deox".into()));
    let app = PathBuf::from(
        env::var_os("DEOX_APP").unwrap_or_else(|| "../../examples/plico/src/main.dx".into()),
    );
    if deox.is_file() {
        println!("cargo:rerun-if-changed={}", deox.display());
    }
    println!("cargo:rerun-if-changed={}", app.parent().unwrap().display());
    if let Some(dirs) = env::var_os("DEOX_PLICO_WATCH") {
        for dir in env::split_paths(&dirs) {
            println!("cargo:rerun-if-changed={}", dir.display());
        }
    } else {
        println!("cargo:rerun-if-changed=../../packages/plico");
    }
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    for (emit, file) in [("staticlib", "libdeox_ui.a"), ("rust", "bindings.rs")] {
        let status = Command::new(&deox)
            .arg("build")
            .arg(&app)
            .args(["--profile", "release", "-O2", "--emit", emit, "-o"])
            .arg(out.join(file))
            .status()
            .expect("start the Deox compiler");
        assert!(status.success(), "Deox {emit} build failed");
    }
    println!("cargo:rustc-link-search=native={}", out.display());
    println!("cargo:rustc-link-lib=static=deox_ui");
}
