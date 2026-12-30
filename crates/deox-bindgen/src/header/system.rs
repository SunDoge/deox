use super::{Options, Result};
pub use deox_compiler::NativeLibraries as Libraries;
use deox_compiler::target::{HOST, Target};
use std::{env, path::PathBuf, process::Command};

impl Options {
    pub fn target(&self) -> Result<Target> {
        Ok(self
            .target
            .as_deref()
            .filter(|&t| t != "native")
            .map(Target::parse)
            .transpose()?
            .unwrap_or(HOST))
    }

    /// Resolve before looking up cached declarations. Never forward arbitrary
    /// pkg-config arguments to Clang, the linker, or a shell.
    pub fn resolve_libraries(&mut self) -> Result<Libraries> {
        let mut libs = Libraries::default();
        if self.pkg_config.is_empty() {
            return Ok(libs);
        }
        for package in &self.pkg_config {
            if package.is_empty()
                || package.starts_with('-')
                || !package
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._+-".contains(&b))
            {
                return Err(format!("invalid pkg-config package {package:?}"));
            }
        }
        if self.target()?.rust != HOST.rust
            && env::var_os("PKG_CONFIG_LIBDIR").is_none_or(|v| v.is_empty())
        {
            return Err(
                "cross-target pkg-config requires PKG_CONFIG_LIBDIR for the target SDK".into(),
            );
        }
        let out = Command::new(env::var_os("PKG_CONFIG").unwrap_or_else(|| "pkg-config".into()))
            .args(["--cflags", "--libs"])
            .args(&self.pkg_config)
            .output()
            .map_err(|e| format!("cannot run pkg-config: {e}"))?;
        if !out.status.success() {
            return Err(format!(
                "pkg-config for {}: {}",
                self.pkg_config.join(", "),
                String::from_utf8_lossy(&out.stderr).trim()
            ));
        }
        let flags =
            std::str::from_utf8(&out.stdout).map_err(|_| "invalid UTF-8 from pkg-config")?;
        let flags = shlex::split(flags).ok_or("invalid quoting in pkg-config flags")?;
        let mut args = flags.iter();
        while let Some(flag) = args.next() {
            let mut value = |prefix: &str| -> Result<&str> {
                let s = &flag[prefix.len()..];
                if !s.is_empty() {
                    return Ok(s);
                }
                args.next()
                    .map(String::as_str)
                    .filter(|s| !s.is_empty() && !s.starts_with('-'))
                    .ok_or_else(|| format!("missing value for pkg-config flag {prefix}"))
            };
            if flag.starts_with("-I") {
                self.include_dir.push(PathBuf::from(value("-I")?));
            } else if flag.starts_with("-D") {
                self.define.push(value("-D")?.to_owned());
            } else if flag.starts_with("-L") {
                libs.library_dirs.push(PathBuf::from(value("-L")?));
            } else if flag.starts_with("-l") {
                libs.libraries.push(value("-l")?.to_owned());
            } else if flag == "-pthread" {
                self.define.push("_REENTRANT".to_owned());
                libs.libraries.push("pthread".to_owned());
            } else {
                return Err(format!("unsupported pkg-config flag {flag:?}"));
            }
        }
        self.pkg_config.clear();
        Ok(libs)
    }
}
