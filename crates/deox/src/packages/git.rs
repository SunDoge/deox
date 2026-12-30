//! Pinned builds hit the published tree directly. Only a miss or explicit
//! update takes the per-repository lock and starts Git.
mod sparse;
use super::Result;
use deox_compiler::GitDependency;
use std::{
    env, fs,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub struct Source {
    pub git: String,
    pub reference: String,
}

pub fn oid(s: &str) -> bool {
    matches!(s.len(), 40 | 64)
        && s.bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}

fn valid_url(s: &str) -> bool {
    if s.is_empty() || s.chars().any(char::is_control) {
        return false;
    }
    if Path::new(s).is_absolute() || s.starts_with("file:///") {
        return true;
    }
    if s.contains(['?', '#', ' ', '\\']) {
        return false;
    }
    if let Some((host, path)) = s.strip_prefix("git@").and_then(|s| s.split_once(':')) {
        return !host.is_empty() && !host.starts_with('-') && !path.is_empty();
    }
    let Some((scheme, location)) = s.split_once("://") else {
        return false;
    };
    let Some((host, path)) = location.split_once('/') else {
        return false;
    };
    if host.is_empty() || host.starts_with('-') || path.is_empty() {
        return false;
    }
    match scheme {
        "https" | "http" => !host.contains('@'),
        "ssh" => !host
            .split_once('@')
            .is_some_and(|(user, name)| user.contains(':') || name.starts_with('-')),
        _ => false,
    }
}

fn valid_ref(name: &str) -> bool {
    !name.starts_with('-')
        && !name.ends_with('.')
        && !name.contains("..")
        && !name.contains("@{")
        && !name
            .chars()
            .any(|c| c.is_control() || " ~^:?*[\\".contains(c))
        && name
            .split('/')
            .all(|s| !s.is_empty() && !s.starts_with('.') && !s.ends_with(".lock"))
}

impl Source {
    pub fn new(spec: &GitDependency) -> Result<Self> {
        if !valid_url(&spec.git) {
            return Err("expected a Git HTTPS or SSH URL without embedded credentials, an absolute path, or file:///...".into());
        }
        let reference = if let Some(rev) = &spec.rev {
            let value = rev.to_ascii_lowercase();
            if !oid(&value) {
                return Err(
                    "rev must be a full Git commit ID. Use branch or tag for a named ref".into(),
                );
            }
            value
        } else if let Some(name) = spec.branch.as_ref().or(spec.tag.as_ref()) {
            if !valid_ref(name) {
                return Err(format!("invalid Git reference {name:?}"));
            }
            let kind = if spec.branch.is_some() {
                "heads"
            } else {
                "tags"
            };
            format!("refs/{kind}/{name}")
        } else {
            "HEAD".to_owned()
        };
        Ok(Self {
            git: spec.git.clone(),
            reference,
        })
    }

    pub fn revision(&self) -> Option<&str> {
        oid(&self.reference).then_some(&self.reference)
    }
}

fn git() -> Command {
    let mut cmd = Command::new("git");
    // A build started in a hook or worktree must not alter the caller's Git
    // index or object store. No recursive submodules or checkout hooks.
    for key in [
        "GIT_DIR",
        "GIT_WORK_TREE",
        "GIT_COMMON_DIR",
        "GIT_INDEX_FILE",
        "GIT_OBJECT_DIRECTORY",
        "GIT_ALTERNATE_OBJECT_DIRECTORIES",
        "GIT_NAMESPACE",
        "GIT_PREFIX",
    ] {
        cmd.env_remove(key);
    }
    cmd.stdin(Stdio::null())
        .env("GIT_TERMINAL_PROMPT", "0")
        .args([
            "-c",
            "core.hooksPath=/dev/null",
            "-c",
            "core.symlinks=false",
            "-c",
            "core.autocrlf=false",
            "-c",
            "protocol.allow=never",
            "-c",
            "protocol.https.allow=always",
            "-c",
            "protocol.http.allow=always",
            "-c",
            "protocol.ssh.allow=always",
            "-c",
            "protocol.file.allow=always",
        ]);
    cmd
}

fn run(cmd: &mut Command) -> Result<String> {
    let out = cmd.output().map_err(|e| format!("cannot run git: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "git failed ({}): {}",
            out.status,
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
}

fn git_cache() -> Result<PathBuf> {
    let base = env::var_os("DEOX_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(crate::cache::default_dir)
        .ok_or("set DEOX_HOME or HOME to cache Git dependencies")?;
    std::path::absolute(base.join("git")).map_err(|e| e.to_string())
}

// Resolve annotated tags to their commit. This also identifies the object
// format before initializing a new bare repository. No request for a pin.
fn remote_commit(source: &Source) -> Result<String> {
    let peeled = format!("{}^{{}}", source.reference);
    let out = run(git().args(["ls-remote", "--", &source.git, &source.reference, &peeled]))?;
    for name in [&peeled, &source.reference] {
        if let Some((id, _)) = out
            .lines()
            .filter_map(|s| s.split_once('\t'))
            .find(|(id, tag)| *tag == name && oid(id))
        {
            return Ok(id.to_owned());
        }
    }
    Err(format!(
        "Git reference {} not found in {}",
        source.reference, source.git
    ))
}

fn read_only(dir: &Path) -> std::io::Result<()> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let kind = entry.file_type()?;
        if kind.is_dir() {
            read_only(&entry.path())?;
        } else if kind.is_file() {
            let mut permissions = entry.metadata()?.permissions();
            permissions.set_readonly(true);
            fs::set_permissions(entry.path(), permissions)?;
        }
    }
    Ok(())
}

pub fn checkout(
    source: &Source,
    pin: Option<&str>,
    subdir: &Path,
    offline: bool,
) -> Result<(String, PathBuf)> {
    let root = git_cache()?.join(blake3::hash(source.git.as_bytes()).to_hex().as_str());
    let revision = pin.or_else(|| source.revision());
    let expected = match revision {
        Some(id) => id.to_owned(),
        None if offline => {
            return Err(format!(
                "{} {} is not pinned (--offline). Run deox fetch",
                source.git, source.reference
            ));
        }
        None => remote_commit(source)?,
    };
    let subdir = subdir
        .components()
        .filter(|c| !matches!(c, std::path::Component::CurDir))
        .collect::<PathBuf>();
    let snapshot = root.join(&expected);
    let cached = || sparse::cached(&snapshot, &subdir).map(|dir| (expected.clone(), dir));
    if let Some(hit) = cached() {
        return Ok(hit);
    }
    if offline {
        return Err(format!(
            "{} {expected} directory {:?} is not cached (--offline). Run deox fetch",
            source.git, subdir
        ));
    }
    let fail = |e: std::io::Error| format!("{}: {e}", root.display());
    fs::create_dir_all(&root).map_err(fail)?;
    let lock = fs::File::open(&root).map_err(fail)?;
    lock.lock().map_err(fail)?;
    if let Some(hit) = cached() {
        return Ok(hit);
    }

    let format = if expected.len() == 64 {
        "sha256"
    } else {
        "sha1"
    };
    let db = root.join(format!("db-{format}"));
    if !db.join("HEAD").is_file() {
        let mut init = git();
        init.args(["init", "--bare", "--quiet", "--template="]);
        init.arg(format!("--object-format={format}"));
        run(init.arg(&db))?;
    }
    let repo = || {
        let mut cmd = git();
        // Pass the remote only to this operation. No checkout contains a
        // .git directory, credentials, or the user's clone configuration.
        cmd.arg("--git-dir")
            .arg(&db)
            .arg("-c")
            .arg(format!("remote.origin.url={}", source.git))
            .args([
                "-c",
                "remote.origin.promisor=true",
                "-c",
                "remote.origin.partialclonefilter=blob:none",
            ]);
        cmd
    };
    let keep = format!("refs/deox/{expected}");
    if !db.join(&keep).is_file() {
        let want = revision.unwrap_or(&source.reference);
        eprintln!("fetch {} {want}", source.git);
        let mut fetch = repo();
        fetch.args([
            "fetch",
            "--quiet",
            "--no-tags",
            "--no-recurse-submodules",
            "--depth=1",
        ]);
        if !subdir.as_os_str().is_empty() {
            fetch.arg("--filter=blob:none");
        }
        run(fetch.args(["--", "origin", want]))?;
        let commit = run(repo().args(["rev-parse", "--verify", "FETCH_HEAD^{commit}"]))?;
        if commit != expected {
            return Err(format!(
                "Git reference {want} changed during fetch. Retry the command"
            ));
        }
        run(repo().args(["update-ref", &keep, &commit]))?;
    }
    let tree = sparse::publish(repo(), &db, &snapshot, &expected, &subdir)?;
    Ok((expected, tree))
}
