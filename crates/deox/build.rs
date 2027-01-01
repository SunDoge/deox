// Ask the pinned Pixi driver for its native linker invocation once per
// toolchain build. Unknown configurations keep using the normal driver.
#[path = "src/toolchain.rs"]
mod toolchain;
use std::{env, fs, path::PathBuf, process::Command};

fn plan() -> Option<String> {
    let prefix = PathBuf::from(env::var_os("CONDA_PREFIX")?);
    let target = env::var("TARGET").ok()?;
    let darwin = cfg!(target_os = "macos");
    let supported = if darwin {
        target == "aarch64-apple-darwin" && env::var("HOST").ok()? == target
    } else {
        target == "x86_64-unknown-linux-gnu"
    };
    if !prefix.is_absolute() || !supported {
        return None;
    }
    let bin = prefix.join("bin");
    let clang = bin.join("clang");
    let config = bin.join(toolchain::CONFIG);
    let ld = bin.join(toolchain::LINKER);
    for name in toolchain::FILES {
        let f = bin.join(name);
        println!("cargo:rerun-if-changed={}", f.display());
        if !f.is_file() {
            return None;
        }
    }
    let out = Command::new(&clang)
        .args(["-###", "/dev/null"])
        .args(if darwin {
            &["-lm"][..]
        } else {
            &["-Wl,--as-needed", "-lm", "-lpthread"][..]
        })
        .args(["-o", "DEOX_OUTPUT"])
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
    let args = toolchain::link_args(&log, &ld)?;
    if darwin {
        let sdk = args.windows(2).find(|pair| pair[0] == "-syslibroot")?[1];
        let settings = PathBuf::from(sdk).join("SDKSettings.json");
        if !settings.is_file() {
            return None;
        }
        println!("cargo:rerun-if-changed={}", settings.display());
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
    println!("cargo:rerun-if-env-changed=DEOX_DIST");
    let dist = env::var("DEOX_DIST").as_deref() == Ok("1");
    let mut custom = false;
    for &name in toolchain::OVERRIDES {
        println!("cargo:rerun-if-env-changed={name}");
        custom |= name != "LD_LIBRARY_PATH" && env::var_os(name).is_some();
    }
    println!("cargo:rerun-if-changed=src/debug_llvm.c");
    println!("cargo:rerun-if-changed=../../pixi.lock");
    let darwin = env::var("TARGET").as_deref() == Ok("aarch64-apple-darwin");
    let args = if custom || darwin && dist {
        None
    } else {
        plan()
    };
    println!("cargo:rerun-if-env-changed=CARGO_HOME");
    if !dist
        && !darwin
        && let Some(path) = wild()
    {
        println!("cargo:rerun-if-changed={}", path.display());
        println!("cargo:rustc-env=DEOX_WILD={}", path.display());
    }
    // A distribution resolves its own workers relative to bin/deox. Never
    // execute the packager's tools or reuse its absolute linker arguments.
    let register = |key: &str, path: PathBuf| {
        let name = if dist {
            path.file_name().unwrap()
        } else {
            path.as_os_str()
        };
        println!("cargo:rustc-env={key}={}", name.to_string_lossy());
    };
    if args.is_some()
        && !darwin
        && let Some(worker) = debug_worker()
    {
        register("DEOX_DEBUG_WORKER", worker);
    }
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    if darwin
        && args.is_some()
        && let Some(worker) = darwin_worker()
    {
        register("DEOX_DEBUG_WORKER", worker);
    }
    println!("cargo:rerun-if-changed=src/wasm_llvm.cpp");
    println!("cargo:rerun-if-changed=../../lib/wasm.c");
    if dist {
        // Discover a matching optional component after relocation. The native
        // distribution never needs to build or link the Wasm backend.
        println!(
            "cargo:rustc-env=DEOX_WASM_WORKER=wasm/{}/deox-wasm",
            env!("CARGO_PKG_VERSION")
        );
        // Installed components include WASI. The driver checks each file at runtime.
        println!("cargo:rustc-env=DEOX_WASI_RUNTIME=1");
    } else if args.is_some()
        && !darwin
        && let Some(worker) = wasm_worker()
    {
        register("DEOX_WASM_WORKER", worker);
        if wasi_runtime().is_some() {
            println!("cargo:rustc-env=DEOX_WASI_RUNTIME=1");
        }
    }
    fs::write(
        PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("link.args"),
        args.filter(|_| !dist).unwrap_or_default(),
    )
    .unwrap();
}

// Match the deployment target selected by the Pixi driver, including its
// default when MACOSX_DEPLOYMENT_TARGET is unset.
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
fn darwin_worker() -> Option<PathBuf> {
    let prefix = PathBuf::from(env::var_os("CONDA_PREFIX")?);
    let bin = prefix.join("bin");
    let clang = bin.join("clang");
    println!(
        "cargo:rerun-if-changed={}",
        prefix.join("lib/libLLVMAArch64CodeGen.a").display()
    );
    let probe = Command::new(&clang)
        .args(["-x", "c", "/dev/null", "-S", "-emit-llvm", "-o", "-"])
        .output()
        .ok()?;
    let ir = String::from_utf8(probe.stdout).ok()?;
    let triple = ir
        .lines()
        .find_map(|line| line.strip_prefix("target triple = "))?;
    if !probe.status.success() || !triple.starts_with("\"arm64-apple-macosx") {
        return None;
    }
    let config = bin.join("llvm-config");
    let version = Command::new(&config).arg("--version").output().ok()?;
    if !version.stdout.starts_with(b"23.1.") {
        return None;
    }
    let flags = Command::new(&config)
        .args([
            "--link-static",
            "--libs",
            "--system-libs",
            "aarch64codegen",
            "irreader",
        ])
        .output()
        .ok()?;
    if !flags.status.success() {
        return None;
    }
    let worker = PathBuf::from(env::var_os("OUT_DIR")?).join("deox-llc");
    let result = Command::new(clang)
        .arg(format!("-DDEOX_TRIPLE={triple}"))
        .args(["-O2", "src/debug_llvm.c", "-o"])
        .arg(&worker)
        .arg("-Wl,-dead_strip")
        .args(String::from_utf8_lossy(&flags.stdout).split_whitespace())
        .arg("-lc++")
        .output()
        .ok()?;
    if !result.status.success() {
        println!(
            "cargo:warning=Apple LLVM worker disabled: {}",
            String::from_utf8_lossy(&result.stderr)
                .lines()
                .take(5)
                .collect::<Vec<_>>()
                .join(" ")
        );
        return None;
    }
    Some(worker)
}

// Build against the pinned LLVM archives, but link the worker against the
// host C runtime. Pin LLD even on hosts with no /usr/bin/ld.lld: falling
// back to BFD can produce a worker that crashes on the first codegen unit.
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
    println!(
        "cargo:rerun-if-changed={}",
        prefix.join("bin/ld.lld").display()
    );
    let result = Command::new("/usr/bin/cc")
        .env("PATH", "/usr/bin:/bin")
        .arg("-B")
        .arg(prefix.join("bin"))
        .arg("-fuse-ld=lld")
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
            "../../lib/wasm.c",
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
    println!("cargo:rerun-if-env-changed=PATH");
    println!("cargo:rerun-if-changed=../../mise.toml");
    let zig = env::split_paths(&env::var_os("PATH")?)
        .map(|dir| dir.join("zig"))
        .find(|path| path.is_file())?
        .canonicalize()
        .ok()?;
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
