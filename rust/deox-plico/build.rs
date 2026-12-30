use std::{
    env, fs,
    path::{Path, PathBuf},
    process::Command,
};

// Cargo walks entire directories for rerun-if-changed. Fixtures and generated
// screenshots can live alongside the source without invalidating a native link.
fn track_sources(dir: &Path) {
    for entry in fs::read_dir(dir).unwrap_or_else(|e| panic!("{}: {e}", dir.display())) {
        let entry = entry.unwrap();
        let path = entry.path();
        if entry.file_type().unwrap().is_dir() {
            if !matches!(
                entry.file_name().to_str(),
                Some("target" | ".git" | ".pixi" | "node_modules")
            ) {
                track_sources(&path);
            }
        } else if path.extension().is_some_and(|ext| ext == "dx") {
            println!("cargo:rerun-if-changed={}", path.display());
        }
    }
}

fn track_package(dir: &Path) {
    let manifest = dir.join("deox.toml");
    if manifest.is_file() {
        println!("cargo:rerun-if-changed={}", manifest.display());
    }
    let src = dir.join("src");
    track_sources(if src.is_dir() { &src } else { dir });
}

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
    println!("cargo:rerun-if-changed={}", app.display());
    if let Some(dirs) = env::var_os("DEOX_PLICO_WATCH") {
        for dir in env::split_paths(&dirs) {
            track_package(&dir);
        }
    } else {
        let dir = app.parent().unwrap();
        track_package(
            dir.ancestors()
                .find(|p| p.join("deox.toml").is_file())
                .unwrap_or(dir),
        );
        track_package(Path::new("../../packages/plico"));
    }
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    // Only previews need the self-describing snapshot ABI.
    let preview = env::var_os("CARGO_FEATURE_PREVIEW").is_some();
    let (profile, opt) = if preview {
        ("debug", "-O0")
    } else {
        ("release", "-O2")
    };
    for (emit, file) in [("staticlib", "libdeox_ui.a"), ("rust", "bindings.rs")] {
        let status = Command::new(&deox)
            .arg("build")
            .arg(&app)
            .args(["--profile", profile, opt, "--emit", emit, "-o"])
            .arg(out.join(file))
            .status()
            .expect("start the Deox compiler");
        assert!(status.success(), "Deox {emit} build failed");
    }
    println!("cargo:rustc-link-search=native={}", out.display());
    println!("cargo:rustc-link-lib=static=deox_ui");
}
