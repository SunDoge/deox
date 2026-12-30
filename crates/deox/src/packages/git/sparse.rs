//! One immutable tree per commit. Individual packages can be materialized
//! independently, including overlapping subdirectories and sibling path deps.
use super::{Result, read_only, run};
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};

fn marker(snapshot: &Path, dir: &Path) -> PathBuf {
    let digest = blake3::hash(dir.as_os_str().as_encoded_bytes());
    snapshot.join("ready").join(digest.to_hex().as_str())
}

pub fn cached(snapshot: &Path, subdir: &Path) -> Option<PathBuf> {
    // A requested ancestor may have been checked out in full. Existence
    // alone is insufficient: a directory can contain only some children.
    if !subdir.ancestors().any(|p| marker(snapshot, p).is_file()) {
        return None;
    }
    let tree = snapshot.join("tree").canonicalize().ok()?;
    tree.join(subdir).is_dir().then_some(tree)
}

// Non-cone mode avoids downloading unrelated files in the repository root
// and in each ancestor. A package path is always a literal directory.
fn pattern(subdir: &Path) -> Result<String> {
    let path = subdir.to_str().ok_or("expected a UTF-8 Git path")?;
    if path.chars().any(char::is_control) {
        return Err("invalid control character in Git subdirectory".into());
    }
    let mut pattern = String::from("/");
    for c in path.chars() {
        if "\\*?[]".contains(c) {
            pattern.push('\\');
        }
        pattern.push(c);
    }
    pattern.push_str("/\n");
    Ok(pattern)
}

fn merge(src: &Path, dst: &Path) -> std::io::Result<()> {
    if !dst.exists() {
        return fs::rename(src, dst);
    }
    if src.is_dir() && dst.is_dir() {
        for child in fs::read_dir(src)? {
            let child = child?;
            merge(&child.path(), &dst.join(child.file_name()))?;
        }
    }
    // Existing files come from the same commit. Never replace them while
    // another build may be reading their contents or checking timestamps.
    Ok(())
}

pub fn publish(
    mut repo: Command,
    db: &Path,
    snapshot: &Path,
    commit: &str,
    subdir: &Path,
) -> Result<PathBuf> {
    let fail = |e: std::io::Error| format!("{}: {e}", snapshot.display());
    fs::create_dir_all(snapshot.join("ready")).map_err(fail)?;
    let tmp = snapshot.join(format!(".partial-{}", std::process::id()));
    fs::create_dir(&tmp).map_err(fail)?;
    let tmp = crate::Scratch(tmp);
    let tree = tmp.0.join("tree");
    fs::create_dir(&tree).map_err(fail)?;
    let index = tmp.0.join("index");
    if subdir.as_os_str().is_empty() {
        repo.args(["-c", "core.sparseCheckout=false"]);
    } else {
        fs::create_dir_all(db.join("info")).map_err(fail)?;
        fs::write(db.join("info/sparse-checkout"), pattern(subdir)?).map_err(fail)?;
        repo.args([
            "-c",
            "core.sparseCheckout=true",
            "-c",
            "core.sparseCheckoutCone=false",
        ]);
    }
    // Git reads info/sparse-checkout and batches the missing blob requests.
    run(repo
        .arg("--work-tree")
        .arg(&tree)
        .env("GIT_INDEX_FILE", index)
        .args(["read-tree", "--reset", "-u", commit]))
    .map_err(|e| format!("checking out {}: {e}", subdir.display()))?;
    if !tree.join(subdir).is_dir() {
        return Err(format!(
            "missing Git package directory {}",
            subdir.display()
        ));
    }
    read_only(&tree).map_err(fail)?;
    let dest = snapshot.join("tree");
    merge(&tree, &dest).map_err(fail)?;
    // The marker is the publication point, including after a wider checkout
    // absorbed an existing sparse subdirectory.
    fs::File::create(marker(snapshot, subdir)).map_err(fail)?;
    dest.canonicalize().map_err(fail)
}
