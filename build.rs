// Ask the pinned Pixi driver for its native linker invocation once per
// toolchain build. Unknown configurations keep using the normal driver.
#[path = "src/toolchain.rs"]
mod toolchain;
use std::{env, fs, path::PathBuf, process::Command};

fn plan() -> Option<String> {
    let prefix = PathBuf::from(env::var_os("CONDA_PREFIX")?);
    if !prefix.is_absolute() || env::var("TARGET").ok()? != "x86_64-unknown-linux-gnu" {
        return None;
    }
    let bin = prefix.join("bin");
    let clang = bin.join("clang");
    let config = bin.join("x86_64-conda-linux-gnu-clang.cfg");
    let ld = bin.join("x86_64-conda-linux-gnu-ld");
    for name in toolchain::FILES {
        let f = bin.join(name);
        println!("cargo:rerun-if-changed={}", f.display());
        if !f.is_file() {
            return None;
        }
    }
    let out = Command::new(&clang)
        .args(["-###", "/dev/null", "-o", "DEOX_OUTPUT"])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let log = String::from_utf8(out.stderr).ok()?;
    if !log.starts_with("clang version 23.1.")
        || !log.contains(&format!("Configuration file: {}\n", config.display()))
    {
        return None;
    }
    let mut commands = log.lines().filter(|line| line.starts_with(" \""));
    let line = commands.next()?.strip_prefix(" \"")?.strip_suffix('"')?;
    if commands.next().is_some() || line.contains('\\') {
        return None;
    }
    let args: Vec<_> = line.split("\" \"").collect();
    if args[0] != ld.to_str()?
        || args.iter().any(|arg| arg.contains('"'))
        || ["/dev/null", "DEOX_OUTPUT"]
            .iter()
            .any(|v| args.iter().filter(|a| *a == v).count() != 1)
    {
        return None;
    }
    Some(format!(
        "{}\n{}",
        toolchain::identity(&bin)?,
        args.join("\n")
    ))
}

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=src/toolchain.rs");
    println!("cargo:rerun-if-env-changed=CONDA_PREFIX");
    let mut custom = false;
    for &name in toolchain::OVERRIDES {
        println!("cargo:rerun-if-env-changed={name}");
        custom |= name != "LD_LIBRARY_PATH" && env::var_os(name).is_some();
    }
    println!("cargo:rerun-if-changed=src/debug_llvm.c");
    println!("cargo:rerun-if-changed=pixi.lock");
    let args = if custom { None } else { plan() };
    println!("cargo:rerun-if-env-changed=CARGO_HOME");
    if let Some(path) = wild() {
        println!("cargo:rerun-if-changed={}", path.display());
        println!("cargo:rustc-env=DEOX_WILD={}", path.display());
    }
    if args.is_some()
        && let Some(worker) = debug_worker()
    {
        println!("cargo:rustc-env=DEOX_DEBUG_WORKER={}", worker.display());
    }
    fs::write(
        PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("link.args"),
        args.unwrap_or_default(),
    )
    .unwrap();
}

// Build against the pinned LLVM archives, but link the worker against the
// host C runtime. Using Conda's ld here mixes its sysroot with host headers.
fn debug_worker() -> Option<PathBuf> {
    let prefix = PathBuf::from(env::var_os("CONDA_PREFIX")?);
    let config = prefix.join("bin/llvm-config");
    let worker = PathBuf::from(env::var_os("OUT_DIR")?).join("deox-llc");
    let flags = |option: &str| {
        let out = Command::new(&config)
            .args(["--link-static", option, "x86codegen", "irreader"])
            .output()
            .ok()?;
        out.status
            .success()
            .then(|| String::from_utf8_lossy(&out.stdout).into_owned())
    };
    let mut cc = Command::new("/usr/bin/cc");
    cc.env("PATH", "/usr/bin:/bin");
    if std::path::Path::new("/usr/bin/ld.lld").is_file() {
        cc.arg("-fuse-ld=lld");
    }
    let result = cc
        .args(["-O2", "-I"])
        .arg(prefix.join("include"))
        .args(["src/debug_llvm.c", "-o"])
        .arg(&worker)
        .arg("-L")
        .arg(prefix.join("lib"))
        .arg("-Wl,--gc-sections,--exclude-libs,ALL,-s")
        .args(flags("--libs")?.split_whitespace())
        .arg("-lstdc++")
        .args(flags("--system-libs")?.split_whitespace())
        .output()
        .ok()?;
    if !result.status.success() {
        println!(
            "cargo:warning=LLVM debug worker disabled: {}",
            String::from_utf8_lossy(&result.stderr)
                .lines()
                .next()
                .unwrap_or("link failed")
        );
        return None;
    }
    Some(worker)
}

fn wild() -> Option<PathBuf> {
    let path = PathBuf::from(env::var_os("CARGO_HOME")?).join("bin/wild");
    let version = Command::new(&path).arg("--version").output().ok()?;
    (version.status.success() && version.stdout.starts_with(b"Wild 0.10.")).then_some(path)
}
