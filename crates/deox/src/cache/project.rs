//! Project snapshots live outside the source tree. Explicit cache directories
//! keep their existing content-addressed layout and are never cleaned here.
use crate::cli;
use deox_compiler::{Package, Sources};
use std::{
    fs, io,
    os::unix::fs::DirBuilderExt,
    path::{Path, PathBuf},
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Strategy {
    Objects,
    Auto,
    Functions,
}

pub struct Plan {
    pub dir: Option<PathBuf>,
    pub strategy: Strategy,
}

fn directory(project: &Path) -> Option<PathBuf> {
    let base = super::default_dir().filter(|path| path.is_absolute())?;
    let name = blake3::hash(project.as_os_str().as_encoded_bytes());
    Some(base.join("build").join(name.to_hex().as_str()))
}

impl cli::Cache {
    // Header translation runs while discovering the project. Validate the
    // request before resolving even the first dependency or creating a cache.
    pub fn headers(&self, functions: bool) -> Result<Option<PathBuf>, String> {
        if self.no_cache {
            if self.cache_dir.is_some() {
                return Err("--no-cache conflicts with --cache-dir".into());
            }
            if functions {
                return Err("--no-cache conflicts with --function-cache".into());
            }
            return Ok(None);
        }
        Ok(self.cache_dir.clone().or_else(super::default_dir))
    }

    pub fn plan(&self, sources: &Sources, automatic: bool, functions: bool, timings: bool) -> Plan {
        if automatic
            && !self.no_cache
            && self.cache_dir.is_none()
            && let Some(dir) = sources.project_dir().and_then(directory)
        {
            // Fall back to normal compilation if storage is unavailable.
            match fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(&dir)
            {
                Ok(()) if !dir.is_symlink() => {
                    if timings {
                        eprintln!("automatic cache: {}", dir.display());
                    }
                    return Plan {
                        dir: Some(dir),
                        strategy: Strategy::Auto,
                    };
                }
                Err(e) if timings => eprintln!("automatic cache unavailable: {e}"),
                _ => {}
            }
        }
        Plan {
            dir: self.cache_dir.clone(),
            strategy: if functions {
                Strategy::Functions
            } else {
                Strategy::Objects
            },
        }
    }
}

pub(super) fn is_snapshot(path: &Path) -> bool {
    matches!(
        path.extension().and_then(|s| s.to_str()),
        Some("dxf" | "dxe" | "dxr" | "dxs" | "dxm")
    ) && path.file_stem().is_some_and(|s| {
        let name = s.as_encoded_bytes();
        name.len() == 64 && name.iter().all(u8::is_ascii_hexdigit)
    })
}

pub fn clean(args: &cli::Clean) -> io::Result<()> {
    let input = args
        .path
        .as_deref()
        .unwrap_or(Path::new("."))
        .canonicalize()?;
    let dir = if input.is_dir() {
        &input
    } else {
        input.parent().unwrap()
    };
    let project = Package::manifest_dir(dir).unwrap_or(dir);
    let mut files = 0;
    let mut bytes = 0;
    if let Some(dir) = directory(project)
        && dir.try_exists()?
    {
        if dir.is_symlink() {
            return Err(io::Error::other(
                "refusing to clean a symlinked project cache",
            ));
        }
        for entry in fs::read_dir(&dir)? {
            let entry = entry?;
            let path = entry.path();
            // Never recurse or remove unknown files, including temporary
            // files being written by a concurrent build.
            if !entry.file_type()?.is_file() || !is_snapshot(&path) {
                continue;
            }
            let size = entry.metadata()?.len();
            fs::remove_file(path)?;
            files += 1;
            bytes += size;
        }
        if let Err(e) = fs::remove_dir(dir)
            && !matches!(
                e.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::DirectoryNotEmpty
            )
        {
            return Err(e);
        }
    }
    let noun = if files == 1 { "file" } else { "files" };
    println!(
        "Removed {files} cache {noun} ({bytes} bytes) for {}",
        project.display()
    );
    Ok(())
}
