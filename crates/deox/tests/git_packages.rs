//! Use isolated local remotes, without network access or global Git config.
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
};

struct Project(PathBuf);
impl Project {
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!("deox-git-{name}-{}", std::process::id()));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
    fn write(&self, file: &str, text: &str) {
        let path = self.0.join(file);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
    fn repo(&self, dir: &str) -> String {
        let path = self.0.join(dir);
        fs::create_dir(&path).unwrap();
        git(&path, &["init", "-q", "-b", "main"]);
        format!("file://{}", path.display())
    }
    fn commit(&self, dir: &str) -> String {
        let path = self.0.join(dir);
        git(&path, &["add", "."]);
        git(&path, &["commit", "-qm", "version"]);
        git(&path, &["rev-parse", "HEAD"])
    }
    fn lock(&self) -> String {
        fs::read_to_string(self.0.join("deox.lock")).unwrap()
    }
    fn cmd(&self, args: &[&str]) -> Command {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_deox"));
        cmd.current_dir(&self.0)
            .args(args)
            .env("DEOX_HOME", self.0.join("cache"))
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1");
        cmd
    }
    fn run(&self, args: &[&str]) -> String {
        success(self.cmd(args).output().unwrap())
    }
    fn fails(&self, args: &[&str], message: &str) {
        let out = self.cmd(args).output().unwrap();
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(
            !out.status.success() && err.contains(message),
            "{args:?}: {err}"
        );
    }
    fn answer(&self, n: i32) {
        self.run(&["build", "--locked", "--offline", "main.dx", "-o", "out"]);
        assert_eq!(
            Command::new(self.0.join("out")).status().unwrap().code(),
            Some(n)
        );
    }
}
impl Drop for Project {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
fn success(out: Output) -> String {
    let log = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(out.status.success(), "{log}");
    log.trim().to_owned()
}
fn git(dir: &Path, args: &[&str]) -> String {
    success(
        Command::new("git")
            .current_dir(dir)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .args(["-c", "user.name=Deox", "-c", "user.email=test@example.org"])
            .args(args)
            .output()
            .unwrap(),
    )
}

#[test]
fn build_pins_the_first_commit_until_explicit_update() {
    let p = Project::new("branch");
    let url = p.repo("my library");
    p.write("my library/deox.toml", "");
    p.write("my library/src/lib.dx", "pub fn value()->i32 {40}");
    let first = p.commit("my library");
    p.write(
        "deox.toml",
        &format!("[dependencies]\nlib={{git='{url}',branch='main'}}"),
    );
    p.write(
        "main.dx",
        "import lib; fn main()->i32{lib::value()} #[test] fn pinned(){assert(lib::value()==40)}",
    );
    p.fails(&["check", "main.dx", "--locked"], "--locked");
    p.fails(&["check", "main.dx", "--offline"], "--offline");
    assert!(!p.0.join("cache").exists() && !p.0.join("deox.lock").exists());
    p.run(&["check", "main.dx"]);
    let original = p.lock();
    assert!(original.contains(&first) && original.contains("refs/heads/main"));
    p.write("my library/src/lib.dx", "pub fn value()->i32 {42}");
    let next = p.commit("my library");
    // A warm invocation must not start Git. Rehydrate an empty cache using
    // precisely the old commit, after the remote branch has moved.
    success(
        p.cmd(&["check", "main.dx"])
            .env("PATH", "/missing")
            .output()
            .unwrap(),
    );
    fs::remove_dir_all(p.0.join("cache")).unwrap();
    p.run(&["fetch", "--locked"]);
    p.answer(40);
    assert!(
        p.run(&["test", "main.dx", "--offline", "--locked"])
            .contains("1 passed")
    );
    assert_eq!(original, p.lock());
    p.run(&["update", "lib"]);
    assert!(p.lock().contains(&next));
    p.answer(42);
    fs::rename(p.0.join("my library"), p.0.join("unavailable")).unwrap();
    p.run(&["fetch", "--locked", "--offline"]);
    p.fails(&["update"], "git failed");
    assert!(p.lock().contains(&next));
}

#[test]
fn shared_checkouts_tags_subdirectories_and_transitive_packages() {
    let p = Project::new("graph");
    let base = p.repo("base");
    p.write("base/deox.toml", "");
    p.write("base/lib.dx", "pub fn number()->i32 {20}");
    let id = p.commit("base");
    let pkg = p.repo("desk");
    p.write(
        "desk/ui/deox.toml",
        &format!("[dependencies]\nother={{path='../other'}}\nbase={{git='{base}',rev='{id}'}}"),
    );
    p.write(
        "desk/ui/lib.dx",
        "import base; import other; pub fn answer()->i32{base::number()+other::answer()}",
    );
    p.write("desk/other/deox.toml", "");
    p.write("desk/other/src/lib.dx", "pub fn answer()->i32{11}");
    // Nested lockfiles cannot override the entry application's pins.
    p.write("desk/ui/deox.lock", "ignore me");
    let tagged = p.commit("desk");
    git(&p.0.join("desk"), &["tag", "-am", "v1", "v1.0.0"]);
    p.write("deox.toml", &format!("[dependencies]\nui={{git='{pkg}',tag='v1.0.0',subdir='ui'}}\nwidgets={{git='{pkg}',tag='v1.0.0',subdir='other'}}"));
    p.write(
        "main.dx",
        "import ui; import widgets; fn main()->i32 {ui::answer()+widgets::answer()}",
    );
    let log = p.run(&["fetch", "--manifest-path", "deox.toml"]);
    assert_eq!(log.matches("fetch file:").count(), 2, "{log}");
    let lock = p.lock();
    assert_eq!(lock.matches("[[git]]").count(), 2);
    assert!(lock.contains(&tagged) && lock.contains(&id));
    p.answer(42);
    // Another project can use the same lock and cache with no Git or network.
    for file in ["deox.toml", "deox.lock", "main.dx"] {
        p.write(
            &format!("client/{file}"),
            &fs::read_to_string(p.0.join(file)).unwrap(),
        );
    }
    success(
        p.cmd(&["check", "client/main.dx", "--locked", "--offline"])
            .env("PATH", "/missing")
            .output()
            .unwrap(),
    );
}

#[test]
fn selective_updates_do_not_move_unrelated_pins_or_publish_partial_graphs() {
    let p = Project::new("selective");
    let a = p.repo("a");
    let b = p.repo("b");
    p.write("a/deox.toml", "# Package A");
    p.write("b/deox.toml", "");
    let first = p.commit("a");
    let second = p.commit("b");
    p.write(
        "deox.toml",
        &format!("[dependencies]\na={{git='{a}'}}\nb={{git='{b}'}}"),
    );
    p.run(&["fetch"]);
    p.write("a/lib.dx", "pub fn value()->i32{1}");
    p.write("b/lib.dx", "pub fn value()->i32{2}");
    let new_a = p.commit("a");
    let new_b = p.commit("b");
    p.run(&["update", "a"]);
    let lock = p.lock();
    assert!(lock.contains(&new_a) && lock.contains(&second));
    assert!(!lock.contains(&first) && !lock.contains(&new_b));
    p.fails(&["update", "missing"], "direct Git dependency");
    p.write("b/deox.toml", "[dependencies]\nmissing={path='../outside'}");
    p.commit("b");
    p.fails(&["update"], "missing");
    assert_eq!(lock, p.lock());
    p.write("deox.toml", &format!("[dependencies]\na={{git='{a}'}}"));
    p.fails(&["fetch", "--locked"], "--locked");
    p.run(&["fetch", "--offline"]);
    assert!(!p.lock().contains(&second));
}

#[test]
fn profiles_and_unused_imports_do_not_fetch_inactive_dependencies() {
    let p = Project::new("lazy");
    p.write(
        "deox.toml",
        "[dependencies]\nunused={git='file:///missing'}",
    );
    p.write("main.dx","import unused; comptime if build::debug {fn read()->i32{unused::value()}} fn main()->i32{0}");
    p.run(&[
        "check",
        "main.dx",
        "--profile",
        "release",
        "--locked",
        "--offline",
    ]);
    assert!(!p.0.join("deox.lock").exists());
    p.fails(&["check", "main.dx", "--offline"], "--offline");
    p.fails(&["fetch", "--offline"], "--offline");
}

#[test]
fn reject_ambiguous_sources_and_invalid_lockfiles() {
    let p = Project::new("syntax");
    for (spec, error) in [
        ("git='file:///foo', path='bar'", "exactly one"),
        ("git='file:///foo', tag='t', branch='b'", "at most one"),
        ("git='file:///foo', subdir='../bar'", "subdir"),
        ("git='file:///foo', rev='HEAD~1'", "full Git commit"),
        (
            "git='file:///foo', branch='main:other'",
            "invalid Git reference",
        ),
        ("git='file:///foo', tag='--help'", "invalid Git reference"),
        (
            "git='https://name:password@example.org/repo'",
            "without embedded credentials",
        ),
        ("git='--help'", "expected a Git"),
        ("git='file:///foo', brnch='x'", "unknown field"),
    ] {
        p.write("deox.toml", &format!("[dependencies]\na={{{spec}}}"));
        p.fails(&["fetch"], error);
    }
    p.write("deox.toml", "[dependencies]\na={git='file:///foo'}");
    p.write("deox.lock", "version=2");
    p.fails(&["fetch"], "unsupported lock version");
    p.write(
        "deox.lock",
        "version=1\n[[git]]\nurl='file:///foo'\nreference='HEAD'\ncommit='../bad'",
    );
    p.fails(&["fetch"], "invalid Git commit");
    assert!(!p.0.join("cache").exists());
}

#[test]
fn add_preserves_comments_and_validates_the_whole_graph_before_publication() {
    let p = Project::new("add");
    let url = p.repo("math");
    p.write("math/lib/deox.toml", "");
    p.write("math/lib/src/lib.dx", "pub fn double(x:i32)->i32 {x+x}");
    let id = p.commit("math");
    let initial = "# my project\n[dependencies] # keep this\n";
    p.write("deox.toml", initial);
    p.fails(
        &["add", "math", "--git", &url, "--subdir", "missing"],
        "missing",
    );
    p.fails(
        &[
            "add", "math", "--git", &url, "--branch", "main", "--rev", &id,
        ],
        "at most one",
    );
    assert_eq!(fs::read_to_string(p.0.join("deox.toml")).unwrap(), initial);
    assert!(!p.0.join("deox.lock").exists());
    p.run(&[
        "add", "math", "--git", &url, "--subdir", "lib", "--rev", &id,
    ]);
    let text = fs::read_to_string(p.0.join("deox.toml")).unwrap();
    assert!(
        text.contains(initial) && text.contains("math = { git = "),
        "{text}"
    );
    assert!(p.lock().contains(&id));
    p.write(
        "main.dx",
        "import math; fn main()->i32 { math::double(21) }",
    );
    p.answer(42);
    p.fails(&["add", "math", "--git", &url], "already exists");
    assert_eq!(text, fs::read_to_string(p.0.join("deox.toml")).unwrap());
}

#[test]
fn concurrent_cold_fetches_publish_a_single_snapshot_and_lockfile() {
    let p = Project::new("race");
    let url = p.repo("library");
    p.write("library/deox.toml", "");
    p.write("library/lib.dx", "pub fn value()->i32 {42}");
    let id = p.commit("library");
    p.write(
        "deox.toml",
        &format!("[dependencies]\nx={{git='{url}',rev='{id}'}}"),
    );
    p.write("main.dx", "import x; fn main()->i32{x::value()}");
    let jobs: Vec<_> = (0..6)
        .map(|_| {
            p.cmd(&["check", "main.dx"])
                .stderr(std::process::Stdio::piped())
                .spawn()
                .unwrap()
        })
        .collect();
    let log: String = jobs
        .into_iter()
        .map(|child| success(child.wait_with_output().unwrap()))
        .collect();
    assert_eq!(log.matches("fetch file:").count(), 1, "{log}");
    assert_eq!(p.lock().matches("[[git]]").count(), 1);
    p.answer(42);
}

#[test]
fn sparse_checkout_fetches_only_requested_blobs_and_expands_siblings_on_demand() {
    let p = Project::new("sparse");
    let url = p.repo("mono");
    let origin = p.0.join("mono");
    git(&origin, &["config", "uploadpack.allowFilter", "true"]);
    git(
        &origin,
        &["config", "uploadpack.allowAnySHA1InWant", "true"],
    );
    p.write(
        "mono/packages/a [ui]/deox.toml",
        "[dependencies]\nstyle={path='../style'}",
    );
    p.write(
        "mono/packages/a [ui]/lib.dx",
        "import style; pub fn answer()->i32 {style::inc(41)}",
    );
    p.write("mono/packages/style/deox.toml", "# sibling");
    p.write("mono/packages/style/lib.dx", "pub fn inc(x:i32)->i32 {x+1}");
    p.write("mono/packages/unused/deox.toml", "# unrelated");
    p.write("mono/packages/unused/lib.dx", "pub fn spare()->i32{0}");
    p.write(
        "mono/packages/a u/readme",
        "not matched by a literal bracket",
    );
    p.write("mono/packages/readme", "sibling at parent level");
    p.write("mono/deox.toml", "# root");
    p.write("mono/doc/big.bin", &"x".repeat(1024 * 1024));
    let id = p.commit("mono");
    let spec = format!("git='{url}',branch='main'");
    let initial = format!("[dependencies]\nui={{{spec},subdir='packages/a [ui]'}}");
    p.write("deox.toml", &initial);
    p.write("main.dx", "import ui; fn main()->i32{ui::answer()}");
    let log = p.run(&["check", "main.dx"]);
    assert_eq!(log.matches("fetch file:").count(), 1, "{log}");
    let cache = fs::read_dir(p.0.join("cache/git"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let tree = cache.join(&id).join("tree");
    assert!(tree.join("packages/a [ui]/lib.dx").is_file());
    assert!(tree.join("packages/style/lib.dx").is_file());
    assert!(!tree.join("packages/unused").exists());
    assert!(!tree.join("packages/a u").exists());
    assert!(!tree.join("packages/readme").exists());
    assert!(!tree.join("deox.toml").exists());
    assert!(!tree.join("doc").exists());
    // Verify the blob objects themselves are absent, not merely hidden by
    // the sparse index. rev-list --missing=print never fetches missing data.
    let list = git(
        &cache.join("db-sha1"),
        &["rev-list", "--objects", "--missing=print", &id],
    );
    assert_eq!(
        list.lines().filter(|l| l.starts_with('?')).count(),
        6,
        "{list}"
    );
    p.answer(42);
    let lock = p.lock();
    p.write(
        "deox.toml",
        &format!("{initial}\nmore={{{spec},subdir='packages/unused'}}"),
    );
    p.fails(&["fetch", "--locked", "--offline"], "packages/unused");
    p.run(&["fetch", "--locked"]);
    assert!(tree.join("packages/unused/lib.dx").is_file());
    assert!(!tree.join("doc").exists());
    assert_eq!(p.lock(), lock);
    // A later root import may widen the checkout. Preserve published files.
    let file = tree.join("packages/style/lib.dx");
    let time = file.metadata().unwrap().modified().unwrap();
    p.write("deox.toml", &format!("{initial}\nwhole={{{spec}}}"));
    p.run(&["fetch", "--locked"]);
    assert_eq!(file.metadata().unwrap().modified().unwrap(), time);
    assert!(tree.join("doc/big.bin").is_file());
    p.run(&["fetch", "--locked", "--offline"]);
}

#[test]
fn sparse_path_dependency_cannot_escape_the_repository() {
    let p = Project::new("escape");
    let url = p.repo("nested");
    p.write(
        "nested/app/deox.toml",
        "[dependencies]\nleak={path='../../outside'}",
    );
    p.commit("nested");
    p.write(
        "deox.toml",
        &format!("[dependencies]\na={{git='{url}',subdir='app'}}"),
    );
    p.fails(&["fetch"], "outside Git checkout");
    assert!(!p.0.join("deox.lock").exists());
}

#[test]
fn root_pins_one_sparse_std_for_all_packages() {
    let p = Project::new("std");
    let url = p.repo("upstream");
    p.write("upstream/lib/deox.toml", "[package]\nname='std'");
    p.write("upstream/lib/nested/value.dx", "pub fn answer()->i32{42}");
    let first = p.commit("upstream");
    p.write("deox.toml", "[dependencies]\nhelper={path='helper'}");
    p.write(
        "helper/deox.toml",
        "[dependencies]\nstd={git='file:///unreachable'}",
    );
    p.write(
        "helper/lib.dx",
        "import std::nested::value; pub fn answer()->i32{value::answer()}",
    );
    p.write("main.dx", "import helper;fn main()->i32{helper::answer()}");
    p.run(&["add", "std", "--git", &url, "--subdir", "lib"]);
    assert!(p.lock().contains(&first));
    p.answer(42);
    p.write("upstream/lib/nested/value.dx", "pub fn answer()->i32{43}");
    p.commit("upstream");
    p.answer(42);
    p.run(&["update", "std"]);
    p.answer(43);
    p.write("main.dx", "import std::math;fn main()->i32{math::min(1,2)}");
    p.fails(&["check", "--all", "main.dx"], "math.dx");
    p.write("local/math.dx", "pub fn min(a:i32,b:i32)->i32{a}");
    p.run(&["check", "--std-dir", "local", "--offline", "main.dx"]);
}

#[test]
fn downstream_uses_real_std_from_a_locked_offline_checkout() {
    let p = Project::new("downstream");
    let url = p.repo("deox");
    let lib = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../lib");
    for name in [
        "deox.toml",
        "core.dx",
        "memory.dx",
        "io.dx",
        "utf8.dx",
        "ascii.dx",
        "encoding/hex.dx",
        "ffi.dx",
        "fs.dx",
        "path.dx",
        "str.dx",
        "decimal.dx",
        "math.dx",
        "render.dx",
    ] {
        p.write(
            &format!("deox/lib/{name}"),
            &fs::read_to_string(lib.join(name)).unwrap(),
        );
    }
    let revision = p.commit("deox");
    p.write(
        "deox.toml",
        &format!("[dependencies]\nstd={{ git='{url}', rev='{revision}', subdir='lib' }}"),
    );
    p.write(
        "main.dx",
        include_str!("../../../tests/fixtures/std_project.dx"),
    );
    p.fails(&["check", "main.dx", "--locked"], "missing from deox.lock");
    p.run(&["fetch"]);
    fs::rename(p.0.join("deox"), p.0.join("offline")).unwrap();
    p.run(&[
        "check",
        "main.dx",
        "--locked",
        "--offline",
        "--strict",
        "--borrow",
        "--all",
    ]);
    p.run(&["build", "main.dx", "--offline", "--locked", "-o", "client"]);
    let result = Command::new(p.0.join("client"))
        .current_dir(&p.0)
        .status()
        .unwrap();
    assert_eq!(result.code(), Some(42));
    assert_eq!(fs::read(p.0.join("state.txt")).unwrap(), b"4458!");
}
