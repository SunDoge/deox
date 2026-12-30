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
        .args([
            "-###",
            "/dev/null",
            "-Wl,--as-needed",
            "-lm",
            "-o",
            "DEOX_OUTPUT",
        ])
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

// Embed a deterministic snapshot for standalone distribution. Library
// authors can use --std-dir with an existing binary while editing .dx files.
fn bundle_library() {
    use std::fmt::Write;
    println!("cargo:rerun-if-changed=lib");
    let mut names = Vec::new();
    for entry in fs::read_dir("lib").expect("read standard library") {
        let path = entry.unwrap().path();
        if path.extension().is_some_and(|e| e == "dx") && path.is_file() {
            names.push(path.file_stem().unwrap().to_str().unwrap().to_owned());
        }
    }
    names.sort();
    let mut code = String::from("fn bundled(name:&str)->Option<&'static str> {match name {\n");
    for name in names {
        let file = format!("/lib/{name}.dx");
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

fn main() {
    bundle_library();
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
    println!("cargo:rerun-if-changed=src/wasm_llvm.cpp");
    println!("cargo:rerun-if-changed=lib/wasm.c");
    if args.is_some()
        && let Some(worker) = wasm_worker()
    {
        println!("cargo:rustc-env=DEOX_WASM_WORKER={}", worker.display());
        if wasi_runtime().is_some() {
            println!("cargo:rustc-env=DEOX_WASI_RUNTIME=1");
        }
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
        .args(["-O2", "-pthread", "-I"])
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

// Precompile the freestanding runtime once. Link the worker with the pinned
// LLD and the host C++ runtime, independently of the native debug worker.
fn wasm_worker() -> Option<PathBuf> {
    let prefix = PathBuf::from(env::var_os("CONDA_PREFIX")?);
    let bin = prefix.join("bin");
    let dir = PathBuf::from(env::var_os("OUT_DIR")?);
    let worker = dir.join("deox-wasm");
    for name in ["bin/ld.lld", "lib/liblldWasm.a", "lib/liblldCommon.a"] {
        let file = prefix.join(name);
        println!("cargo:rerun-if-changed={}", file.display());
        if !file.is_file() {
            return None;
        }
    }
    let status = Command::new(bin.join("clang"))
        .args([
            "--no-default-config",
            "--target=wasm32-unknown-unknown",
            "-ffreestanding",
            "-fno-stack-protector",
            "-Oz",
            "-c",
            "lib/wasm.c",
            "-o",
        ])
        .arg(dir.join("wasm-runtime.o"))
        .status()
        .ok()?;
    if !status.success() {
        return None;
    }
    // LLD registers all targets even when only its Wasm driver is linked.
    let flags = Command::new(bin.join("llvm-config"))
        .args(["--link-static", "--libs", "--system-libs", "all"])
        .output()
        .ok()?;
    if !flags.status.success() {
        return None;
    }
    let result = Command::new("/usr/bin/c++")
        .env("PATH", "/usr/bin:/bin")
        .arg("-B")
        .arg(bin)
        .args([
            "-fuse-ld=lld",
            "-std=c++17",
            "-fno-rtti",
            "-DNDEBUG",
            "-O2",
            "-I",
        ])
        .arg(prefix.join("include"))
        .args(["src/wasm_llvm.cpp", "-o"])
        .arg(&worker)
        .arg("-L")
        .arg(prefix.join("lib"))
        .args([
            "-Wl,--gc-sections,--exclude-libs,ALL,-s",
            "-llldWasm",
            "-llldCommon",
        ])
        .args(String::from_utf8_lossy(&flags.stdout).split_whitespace())
        .output()
        .ok()?;
    if !result.status.success() {
        println!(
            "cargo:warning=Wasm worker disabled: {}",
            String::from_utf8_lossy(&result.stderr)
                .lines()
                .next()
                .unwrap_or("link failed")
        );
        return None;
    }
    Some(worker)
}

// Ask Zig to prepare the pinned WASI runtime once, including compiler-rt.
// Only copy known files, never replay commands from the driver log.
fn wasi_runtime() -> Option<()> {
    let zig = PathBuf::from(env::var_os("CONDA_PREFIX")?).join("bin/zig");
    println!("cargo:rerun-if-changed={}", zig.display());
    println!("cargo:rerun-if-env-changed=ZIG_LIB_DIR");
    if env::var_os("ZIG_LIB_DIR").is_some() {
        return None;
    }
    let dir = PathBuf::from(env::var_os("OUT_DIR")?);
    fs::write(dir.join("probe.c"), "int main(void) { return 0; }").ok()?;
    let out = Command::new(zig)
        .current_dir(&dir)
        .args([
            "cc",
            "-target",
            "wasm32-wasi",
            "-O2",
            "-v",
            "probe.c",
            "-o",
            "probe.wasm",
        ])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let log = String::from_utf8(out.stderr).ok()?;
    let line = log.lines().find(|line| line.starts_with("wasm-ld "))?;
    for name in toolchain::WASI_RUNTIME {
        let file = line
            .split_whitespace()
            .map(std::path::Path::new)
            .find(|p| p.is_absolute() && p.ends_with(name))?;
        fs::copy(file, dir.join(name)).ok()?;
    }
    Some(())
}
