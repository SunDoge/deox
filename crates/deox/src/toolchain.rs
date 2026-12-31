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
];
#[cfg_attr(not(unix), allow(dead_code))]
pub const FILES: &[&str] = &[
    "clang",
    "x86_64-conda-linux-gnu-ld",
    "x86_64-conda-linux-gnu-clang.cfg",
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
