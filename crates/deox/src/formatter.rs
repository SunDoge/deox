use crate::cli;
use std::{
    collections::BTreeSet,
    fs,
    io::{self, Read, Write},
    path::{Path, PathBuf},
};

fn collect(path: &Path, files: &mut BTreeSet<PathBuf>) -> io::Result<()> {
    let kind = path.symlink_metadata()?.file_type();
    if kind.is_dir() {
        for entry in fs::read_dir(path)? {
            let entry = entry?;
            let child = entry.path();
            let kind = entry.file_type()?;
            if kind.is_dir() {
                let name = entry.file_name();
                if name.as_encoded_bytes().starts_with(b".")
                    || name == "target"
                    || name == "node_modules"
                    || name == "vendor"
                {
                    continue;
                }
                collect(&child, files)?;
            } else if kind.is_file() && child.extension().is_some_and(|s| s == "dx") {
                files.insert(child);
            }
        }
    } else if kind.is_file() && path.extension().is_some_and(|s| s == "dx") {
        files.insert(path.to_owned());
    } else {
        return Err(io::Error::other(
            "expected a .dx file or directory (no symlinks)",
        ));
    }
    Ok(())
}

fn replace(path: &Path, original: &str, output: &str) -> io::Result<()> {
    let temp = path.with_extension(format!("dx.{}.tmp", std::process::id()));
    let mut file = fs::File::create_new(&temp)?;
    let result = (|| {
        file.write_all(output.as_bytes())?;
        file.set_permissions(fs::metadata(path)?.permissions())?;
        if fs::read(path)? != original.as_bytes() {
            return Err(io::Error::other("file changed while formatting"));
        }
        fs::rename(&temp, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result
}

pub fn run(args: &cli::Fmt) -> Result<(), Box<dyn std::error::Error>> {
    if args.stdin {
        if !args.paths.is_empty() || args.check {
            return Err("--stdin cannot be combined with file paths or --check".into());
        }
        let mut source = String::new();
        io::stdin().read_to_string(&mut source)?;
        let output = deox_fmt::format(&source).map_err(|e| format!("<stdin>:{e}"))?;
        io::stdout().write_all(output.as_bytes())?;
        return Ok(());
    }
    let mut files = BTreeSet::new();
    if args.paths.is_empty() {
        collect(Path::new("."), &mut files)?;
    }
    for path in &args.paths {
        collect(path, &mut files).map_err(|e| format!("{}: {e}", path.display()))?;
    }
    // Validate all inputs before writing the first change.
    let mut changes = vec![];
    let mut seen = std::collections::HashSet::new();
    for path in files {
        if !seen.insert(path.canonicalize()?) {
            continue;
        }
        let src = fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        let output = deox_fmt::format(&src).map_err(|e| format!("{}:{e}", path.display()))?;
        if output != src {
            changes.push((path, src, output));
        }
    }
    if args.check && !changes.is_empty() {
        for (path, _, _) in &changes {
            println!("{}", path.display());
        }
        return Err(format!("{} file(s) need formatting", changes.len()).into());
    }
    for (path, src, out) in changes {
        replace(&path, &src, &out).map_err(|e| format!("{}: {e}", path.display()))?;
    }
    Ok(())
}
