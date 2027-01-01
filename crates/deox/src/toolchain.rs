// Compiled by both build.rs and the driver.
use std::path::Path;
#[cfg(unix)]
use std::{fs, os::unix::fs::MetadataExt};

pub const OVERRIDES: &[&str] = &[
    "CCC_OVERRIDE_OPTIONS",
    "CLANG_CONFIG_FILE_SYSTEM_DIR",
    "CLANG_CONFIG_FILE_USER_DIR",
    "COMPILER_PATH",
    "GCC_EXEC_PREFIX",
    "LIBRARY_PATH",
    "LD_LIBRARY_PATH",
    "DEOX_USE_CLANG_LINK",
    #[cfg(target_os = "macos")]
    "MACOSX_DEPLOYMENT_TARGET",
    #[cfg(target_os = "macos")]
    "SDKROOT",
    #[cfg(target_os = "macos")]
    "DEVELOPER_DIR",
];
#[cfg(target_os = "macos")]
pub const LINKER: &str = "ld";
#[cfg(target_os = "macos")]
pub const CONFIG: &str = "arm64-apple-darwin-clang.cfg";
#[cfg(not(target_os = "macos"))]
pub const LINKER: &str = "x86_64-conda-linux-gnu-ld";
#[cfg(not(target_os = "macos"))]
pub const CONFIG: &str = "x86_64-conda-linux-gnu-clang.cfg";
#[cfg_attr(not(unix), allow(dead_code))]
pub const FILES: &[&str] = &[
    "clang",
    LINKER,
    CONFIG,
    #[cfg(target_os = "macos")]
    "llvm-config",
];

#[cfg(not(unix))]
pub fn identity(_: &Path) -> Option<String> {
    None
}

#[cfg(unix)]
pub fn identity(bin: &Path) -> Option<String> {
    let mut key = String::new();
    for f in FILES {
        let m = fs::metadata(bin.join(f)).ok()?;
        if !m.is_file() {
            return None;
        }
        key.push_str(&format!(
            "{}:{}:{}:{}:{};",
            m.dev(),
            m.ino(),
            m.len(),
            m.ctime(),
            m.ctime_nsec()
        ));
    }
    Some(key)
}

pub const WASI_RUNTIME: &[&str] = &["crt1-command.o", "libc.a", "libzigc.a", "libcompiler_rt.a"];

/// Accept a single linker invocation with unambiguous input/output placeholders.
/// These arguments always come from a live toolchain probe, never from disk cache.
pub fn link_args<'a>(log: &'a str, ld: &Path) -> Option<Vec<&'a str>> {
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
    Some(args)
}
