//! Only enumerate known files in owned namespaces. Never recursively delete
//! a cache tree: explicit caches and unrelated files may live alongside it.
use super::{default_dir, project, read_entry};
use crate::cli::CacheCommand;
use std::{
    collections::HashMap,
    fs, io,
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
};

const DAY: Duration = Duration::from_secs(86400);
const DEFAULT_LIMIT: u64 = 5_000_000_000;

fn limit(arg: &str) -> io::Result<u64> {
    let s = arg.to_ascii_lowercase();
    let (n, unit) = s.split_at(s.find(|c: char| !c.is_ascii_digit()).unwrap_or(s.len()));
    let factor = match unit {
        "" | "b" => 1,
        "kb" => 1000,
        "mb" => 1_000_000,
        "gb" => 1_000_000_000,
        "kib" => 1024,
        "mib" => 1 << 20,
        "gib" => 1 << 30,
        _ => {
            return Err(io::Error::other(
                "invalid size unit, use B, KB, MB, GB, KiB, MiB or GiB",
            ));
        }
    };
    n.parse::<u64>()
        .ok()
        .and_then(|v| v.checked_mul(factor))
        .ok_or_else(|| io::Error::other("invalid --max-size"))
}

fn hashed(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|c| c.is_ascii_hexdigit())
}

fn entries(path: &Path) -> io::Result<Vec<fs::DirEntry>> {
    match path.symlink_metadata() {
        Ok(m) if m.is_dir() => fs::read_dir(path)?.collect(),
        Ok(_) => Ok(vec![]),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(vec![]),
        Err(e) => Err(e),
    }
}

#[derive(Default)]
struct Group {
    paths: Vec<PathBuf>,
    bytes: u64,
    last: Option<SystemTime>,
}
impl Group {
    fn add(&mut self, entry: fs::DirEntry) -> io::Result<()> {
        let m = entry.metadata()?;
        if m.is_file() {
            self.bytes += m.len();
            self.last = self.last.max(m.modified().ok());
            self.paths.push(entry.path());
        }
        Ok(())
    }
}

fn scan(root: &Path, projects: bool) -> io::Result<Vec<Group>> {
    let mut groups = vec![];
    if projects {
        for dir in entries(&root.join("build"))? {
            if !dir.file_type()?.is_dir() || !hashed(&dir.file_name().to_string_lossy()) {
                continue;
            }
            let mut group = Group::default();
            for file in entries(&dir.path())? {
                if project::is_snapshot(&file.path()) {
                    group.add(file)?;
                }
            }
            groups.push(group);
        }
        for file in entries(root)? {
            let path = file.path();
            if path.extension().is_some_and(|x| x == "dxh")
                && path
                    .file_stem()
                    .and_then(|x| x.to_str())
                    .is_some_and(hashed)
            {
                let mut header = Group::default();
                header.add(file)?;
                groups.push(header);
            }
        }
    }
    let base = root.join("shared-v1");
    if base.is_symlink() {
        return Ok(groups);
    }
    let mut blobs = HashMap::<blake3::Hash, Group>::new();
    for (folder, ext) in [("cas", "dxo"), ("actions", "dxa"), ("actions", "dxi")] {
        for file in entries(&base.join(folder))? {
            let path = file.path();
            if !file.file_type()?.is_file() || path.extension().is_none_or(|v| v != ext) {
                continue;
            }
            let Some(key) = path
                .file_stem()
                .and_then(|x| x.to_str())
                .and_then(|x| blake3::Hash::from_hex(x).ok())
            else {
                continue;
            };
            if ext == "dxi" {
                let mut index = Group::default();
                index.add(file)?;
                groups.push(index);
                continue;
            }
            let output = if ext == "dxa" {
                read_entry(&path)
                    .and_then(|d| d.try_into().ok())
                    .map(blake3::Hash::from_bytes)
                    .unwrap_or(key)
            } else {
                key
            };
            blobs.entry(output).or_default().add(file)?;
        }
    }
    groups.extend(blobs.into_values());
    Ok(groups)
}

fn reclaim(mut groups: Vec<Group>, max: u64, report: bool) -> io::Result<()> {
    groups.sort_unstable_by_key(|g| g.last);
    let mut total: u64 = groups.iter().map(|g| g.bytes).sum();
    let mut removed = 0;
    for g in groups {
        if total <= max
            && g.last
                .and_then(|t| t.elapsed().ok())
                .is_none_or(|age| age < DAY * 30)
        {
            break;
        }
        for path in g.paths {
            match fs::remove_file(path) {
                Ok(()) => removed += 1,
                Err(e) if e.kind() == io::ErrorKind::NotFound => (),
                Err(e) => return Err(e),
            }
        }
        total -= g.bytes;
    }
    if report {
        println!("Removed {removed} cache files, {total} bytes retained");
    }
    Ok(())
}

pub(super) fn periodic(base: &Path) {
    let stamp = base.join("last-gc");
    if stamp.symlink_metadata().is_ok_and(|m| {
        !m.is_file()
            || m.modified()
                .ok()
                .and_then(|t| t.elapsed().ok())
                .is_none_or(|age| age < DAY)
    }) {
        return;
    }
    if let Ok(file) = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(stamp)
        && file.try_lock().is_ok()
        && file.set_modified(SystemTime::now()).is_ok()
        && let Ok(groups) = scan(base.parent().unwrap(), false)
    {
        let _ = reclaim(groups, DEFAULT_LIMIT, false);
    }
}

pub fn manage(args: &CacheCommand) -> io::Result<()> {
    let root = default_dir()
        .filter(|p| p.is_absolute())
        .ok_or_else(|| io::Error::other("set HOME or XDG_CACHE_HOME"))?;
    if args.action != "gc" && args.max_size.is_some() {
        return Err(io::Error::other("--max-size requires cache gc"));
    }
    if root.is_symlink() {
        return Err(io::Error::other("refusing symlinked cache root"));
    }
    match args.action.as_str() {
        "stats" => {
            let groups = scan(&root, true)?;
            println!("Cache: {}", root.display());
            for (label, exts) in [
                ("Objects", &["dxo"][..]),
                ("Actions", &["dxa"]),
                ("Frontend indexes", &["dxi"]),
                ("Headers", &["dxh"]),
                ("Snapshots", &["dxf", "dxm", "dxr", "dxc", "dxe", "dxs"]),
            ] {
                let count = groups
                    .iter()
                    .flat_map(|g| &g.paths)
                    .filter(|p| {
                        p.extension()
                            .and_then(|e| e.to_str())
                            .is_some_and(|e| exts.contains(&e))
                    })
                    .count();
                println!("{label}: {count}");
            }
            println!(
                "Total: {} bytes",
                groups.iter().map(|g| g.bytes).sum::<u64>()
            );
            Ok(())
        }
        "gc" | "clean" => {
            let max = if args.action == "clean" {
                0
            } else {
                args.max_size
                    .as_deref()
                    .map(limit)
                    .transpose()?
                    .unwrap_or(DEFAULT_LIMIT)
            };
            reclaim(scan(&root, true)?, max, true)
        }
        _ => Err(io::Error::other("expected cache stats, gc or clean")),
    }
}
