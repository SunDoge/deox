//! Run the public CLI in isolated projects, including the Clang fallback.
use std::{
    fs,
    path::PathBuf,
    process::{Command, Output},
};

struct Project(PathBuf);
impl Project {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("deox-auto-{name}-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        fs::create_dir(dir.join("src")).unwrap();
        Self(dir)
    }
    fn write(&self, path: &str, content: &str) {
        fs::write(self.0.join(path), content).unwrap();
    }
    fn cmd(&self, args: &[&str]) -> Command {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_deox"));
        cmd.current_dir(&self.0)
            .env_remove("LD_LIBRARY_PATH")
            .env("XDG_CACHE_HOME", self.0.join("cache"))
            .args(args);
        cmd
    }
    fn run(&self, args: &[&str]) -> String {
        success(self.cmd(args).output().unwrap())
    }
    fn build(&self, options: &[&str], status: i32) -> String {
        let log = success(
            self.cmd(&["build", "src/main.dx", "--timings", "-o", "app"])
                .args(options)
                .output()
                .unwrap(),
        );
        assert_eq!(
            Command::new(self.0.join("app")).status().unwrap().code(),
            Some(status),
            "{log}"
        );
        log
    }
    fn cache(&self) -> PathBuf {
        let paths = fs::read_dir(self.0.join("cache/deox/build"))
            .unwrap()
            .map(|e| e.unwrap().path())
            .collect::<Vec<_>>();
        assert_eq!(paths.len(), 1, "{paths:?}");
        paths[0].clone()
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
    log
}

const HIT: &str = "source + object cache hit";
const PROGRAM: &str = "extern fn getpid()->i32;
fn inc(x:i32)->i32{x+42}
fn main()->i32{let n=getpid();inc(n)-n}
#[test] fn arithmetic(){assert(inc(0)==42)}";

#[test]
fn project_debug_builds_and_tests_reuse_separate_latest_snapshots() {
    let p = Project::new("reuse");
    p.write("deox.toml", "");
    p.write("src/main.dx", PROGRAM);
    let first = p.build(&[], 42);
    assert!(
        first.contains("automatic cache:") && !first.contains(HIT),
        "{first}"
    );
    let worker = first.contains("LLVM debug codegen");
    if worker {
        assert!(first.contains("debug cache: per function"), "{first}");
    }
    let test = ["test", "src/main.dx", "--timings"];
    assert!(!p.run(&test).contains(HIT));
    let hit = p.run(&test);
    assert!(hit.contains(HIT) && hit.contains("1 passed"), "{hit}");
    assert!(p.build(&["-O0"], 42).contains(HIT));
    let count = || fs::read_dir(p.cache()).unwrap().count();
    let files = count();
    for n in 43..=47 {
        p.write("src/main.dx", &PROGRAM.replace("+42", &format!("+{n}")));
        let log = p.build(&[], n);
        assert!(!log.contains(HIT), "{log}");
        if worker {
            assert!(log.contains("1 reused, 1 compiled"), "{log}");
        }
        assert_eq!(count(), files);
    }
    assert!(p.build(&[], 47).contains(HIT));
    // An invalid edit must never be hidden by either cached build.
    p.write("src/main.dx", "fn main()->i32{unknown}");
    assert!(
        !p.cmd(&["build", "src/main.dx", "-o", "app"])
            .output()
            .unwrap()
            .status
            .success()
    );
    p.write("src/main.dx", &PROGRAM.replace("+42", "+47"));
    assert!(p.build(&[], 47).contains(HIT));
}

#[test]
fn standalone_builds_skip_the_cache_but_tests_and_local_imports_opt_in() {
    let p = Project::new("standalone");
    p.write(
        "src/main.dx",
        "import std::core;
        fn main()->i32{core::unwrap_or(core::Option::<i32>::Some(42), 0)}
        #[test] fn example(){assert(true)}",
    );
    assert!(!p.build(&[], 42).contains("automatic cache:"));
    p.run(&["test", "src/main.dx", "--list"]);
    p.run(&["test", "src/main.dx", "--profile", "release"]);
    assert!(!p.0.join("cache").exists());
    let test = ["test", "src/main.dx", "--timings"];
    p.run(&test);
    assert!(p.run(&test).contains(HIT));
    p.write(
        "src/main.dx",
        "import app::helper; fn main()->i32{helper::result()}",
    );
    p.write("src/helper.dx", "pub fn result()->i32{41}");
    p.build(&[], 41);
    assert!(p.build(&[], 41).contains(HIT));
    p.write("src/helper.dx", "pub fn result()->i32{42}");
    assert!(!p.build(&[], 42).contains(HIT));
    let cache = p.cache();
    p.run(&["clean", "src/main.dx"]);
    assert!(!cache.exists());
}

#[test]
fn opt_out_and_ineligible_builds_do_not_read_or_publish_snapshots() {
    let p = Project::new("opt-out");
    p.write("deox.toml", "");
    p.write("src/main.dx", PROGRAM);
    for flags in [
        &["--no-cache"][..],
        &["-O2"],
        &["--profile=release"],
        &["--backend=llvm"],
    ] {
        assert!(!p.build(flags, 42).contains("automatic cache:"));
    }
    p.run(&["build", "src/main.dx", "--emit", "llvm-ir", "-o", "code.ll"]);
    p.run(&["test", "src/main.dx", "--no-cache"]);
    p.run(&["test", "src/main.dx", "--profile=release"]);
    assert!(!p.0.join("cache").exists());
    for flag in ["--cache-dir=manual", "--function-cache"] {
        let out = p
            .cmd(&["build", "src/main.dx", "--no-cache", flag])
            .output()
            .unwrap();
        assert!(
            !out.status.success()
                && String::from_utf8_lossy(&out.stderr).contains("--no-cache conflicts")
        );
    }
    p.build(&[], 42);
    assert!(!p.build(&["--no-cache"], 42).contains(HIT));
    p.write("src/main.dx", &PROGRAM.replace("+42", "+43"));
    p.build(&["--no-cache"], 43);
    p.write("src/main.dx", PROGRAM);
    assert!(p.build(&[], 42).contains(HIT));
}

#[test]
fn automatic_partition_uses_live_definitions_and_recovers_across_the_cutoff() {
    let p = Project::new("threshold");
    p.write("deox.toml", "");
    let program = |n: usize, extra: i32| {
        let mut s = String::from("extern fn getpid()->i32;\n");
        for i in 0..200 {
            let value = if i == 42 { extra } else { 0 };
            s += &format!("fn helper_{i}(x:i32)->i32{{x+{value}}}\n");
        }
        s += "fn main()->i32{let start=getpid();let mut x=start;\n";
        for i in 0..n {
            s += &format!("x=helper_{i}(x);\n");
        }
        s + "x-start}"
    };
    // One main plus 127 or 128 helpers. Unreferenced helpers do not count.
    for (n, mode) in [
        (127, "per function"),
        (128, "grouped"),
        (127, "per function"),
    ] {
        p.write("src/main.dx", &program(n, 41));
        let cold = p.build(&[], 41);
        assert!(p.build(&[], 41).contains(HIT));
        p.write("src/main.dx", &program(n, 42));
        let edit = p.build(&[], 42);
        if cold.contains("LLVM debug codegen") {
            assert!(cold.contains(&format!("debug cache: {mode}")), "{cold}");
            let reused = if n == 127 { 127 } else { 3 };
            assert!(
                edit.contains(&format!("{reused} reused, 1 compiled")),
                "{edit}"
            );
            if n == 128 {
                let dir = p.cache();
                let flags = ["--function-cache", "--cache-dir", dir.to_str().unwrap()];
                assert!(p.build(&flags, 42).contains("debug cache: per function"));
                assert!(p.build(&flags, 42).contains(HIT));
                assert!(p.build(&[], 42).contains("debug cache: grouped"));
            }
        }
    }
}

#[test]
fn cleaning_is_scoped_and_preserves_outputs_explicit_caches_and_unrelated_files() {
    let p = Project::new("clean");
    p.write("deox.toml", "");
    p.write("src/main.dx", PROGRAM);
    p.build(&[], 42);
    let cache = p.cache();
    p.build(&["--cache-dir=manual"], 42);
    fs::write(cache.join("keep.dxf"), "unrelated").unwrap();
    fs::create_dir(p.0.join("other")).unwrap();
    p.write("other/deox.toml", "");
    p.write("other/main.dx", PROGRAM);
    let other = ["build", "other/main.dx", "--timings", "-o", "other/app"];
    p.run(&other);
    // Cleaning should not need to parse a manifest or resolve dependencies.
    p.write("deox.toml", "[broken");
    success(
        p.cmd(&["clean"])
            .current_dir(p.0.join("src"))
            .output()
            .unwrap(),
    );
    assert!(p.run(&["clean"]).contains("Removed 0"));
    assert_eq!(
        fs::read_to_string(cache.join("keep.dxf")).unwrap(),
        "unrelated"
    );
    assert_eq!(
        Command::new(p.0.join("app")).status().unwrap().code(),
        Some(42)
    );
    p.write("deox.toml", "");
    assert!(p.run(&other).contains(HIT));
    assert!(p.build(&["--cache-dir=manual"], 42).contains(HIT));
    assert!(!p.build(&[], 42).contains(HIT));
}

#[test]
fn single_object_and_static_library_keep_abi_bindings_and_avoid_history() {
    let p = Project::new("libs");
    p.write("deox.toml", "");
    let build = |kind: &str| {
        p.run(&[
            "build",
            "src/main.dx",
            "--emit",
            kind,
            "--rust-bindings",
            "bindings.rs",
            "--timings",
            "-o",
            "out",
        ])
    };
    for kind in ["obj", "staticlib"] {
        p.write("src/main.dx", "#[export] fn answer(x:i32)->i32{x+1}");
        assert!(!build(kind).contains(HIT));
        let before = fs::read(p.0.join("out")).unwrap();
        let bindings = fs::read(p.0.join("bindings.rs")).unwrap();
        let hit = build(kind);
        assert!(
            hit.contains(HIT) && hit.contains("bindings cache hit"),
            "{hit}"
        );
        assert_eq!(before, fs::read(p.0.join("out")).unwrap());
        p.write("src/main.dx", "#[export] fn answer(x:i32)->i32{x+2}");
        assert!(!build(kind).contains(HIT));
        assert_ne!(before, fs::read(p.0.join("out")).unwrap());
        assert_eq!(bindings, fs::read(p.0.join("bindings.rs")).unwrap());
    }
    assert_eq!(fs::read_dir(p.cache()).unwrap().count(), 3);
    p.run(&["clean"]);
    assert!(!build("obj").contains(HIT));
}

#[test]
fn clang_fallback_and_missing_cache_storage_keep_working() {
    let p = Project::new("fallback");
    p.write("deox.toml", "");
    p.write("src/main.dx", PROGRAM);
    let run = || {
        success(
            p.cmd(&["build", "src/main.dx", "--timings", "-o", "app"])
                .env("DEOX_USE_CLANG_LINK", "1")
                .output()
                .unwrap(),
        )
    };
    assert!(!run().contains(HIT));
    assert!(run().contains(HIT));
    assert_eq!(fs::read_dir(p.cache()).unwrap().count(), 1);
    // Point the XDG base at a regular file. The build must still succeed.
    let out = p
        .cmd(&["build", "src/main.dx", "--timings", "-o", "app"])
        .env("XDG_CACHE_HOME", p.0.join("deox.toml"))
        .output()
        .unwrap();
    assert!(!success(out).contains(HIT));
    assert_eq!(
        Command::new(p.0.join("app")).status().unwrap().code(),
        Some(42)
    );
}

#[test]
fn no_cache_also_bypasses_default_c_header_translation() {
    let p = Project::new("headers");
    p.write("deox.toml", "[dependencies.capi]\nheader='api.h'");
    p.write("api.h", "#define ANSWER 42\n");
    p.write("src/main.dx", "import capi;fn main()->i32{capi::ANSWER()}");
    let no_cache = ["check", "src/main.dx", "--timings", "--no-cache"];
    assert!(p.run(&no_cache).contains("C header capi translated"));
    assert!(!p.0.join("cache").exists());
    assert!(p.build(&[], 42).contains("C header capi translated"));
    assert!(p.build(&[], 42).contains("C header capi cache hit"));
    assert!(
        p.build(&["--no-cache"], 42)
            .contains("C header capi translated")
    );
}

#[test]
fn home_fallback_skips_a_symlinked_cache_and_never_cleans_its_target() {
    let p = Project::new("home");
    p.write("deox.toml", "");
    p.write("src/main.dx", PROGRAM);
    let cmd = |args: &[&str]| {
        p.cmd(args)
            .env_remove("XDG_CACHE_HOME")
            .env("HOME", &p.0)
            .output()
            .unwrap()
    };
    let build = ["build", "src/main.dx", "--timings"];
    success(cmd(&build));
    assert!(success(cmd(&build)).contains(HIT));
    let dir = fs::read_dir(p.0.join(".cache/deox/build"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let saved = p.0.join("saved");
    fs::rename(&dir, &saved).unwrap();
    std::os::unix::fs::symlink(&saved, &dir).unwrap();
    assert!(!success(cmd(&build)).contains(HIT));
    assert!(!cmd(&["clean"]).status.success());
    fs::remove_file(&dir).unwrap();
    fs::rename(&saved, &dir).unwrap();
    assert!(success(cmd(&build)).contains(HIT));
}

#[test]
fn frontend_reuses_verified_siblings_and_rechecks_every_dirty_module() {
    let p = Project::new("frontend");
    let main = "import app::helper; import app::other; fn main()->i32{helper::add()+other::n()}";
    let helper = "fn one()->i32{1} pub fn add()->i32{one()+1}";
    p.write("src/main.dx", main);
    p.write("src/helper.dx", helper);
    p.write("src/other.dx", "pub fn n()->i32{3}");
    let cold = p.build(&[], 5);
    assert!(cold.contains("frontend cache save:"), "{cold}");
    let checkpoint = fs::read_dir(p.cache())
        .unwrap()
        .map(|e| e.unwrap().path())
        .find(|path| path.extension().is_some_and(|s| s == "dxm"))
        .unwrap();
    let original = fs::read(&checkpoint).unwrap();
    p.write(
        "src/helper.dx",
        &helper.replace("{1}", "{10+7}").replace("+1}", "+4}"),
    );
    let log = p.build(&[], 24);
    assert!(
        log.contains(
            "2 modules reused, 1 changed; 2 typed bodies reused, 2 checked; 2 MIR reused, 2 lowered"
        ),
        "{log}"
    );
    assert!(p.build(&[], 24).contains(HIT));
    p.write("src/other.dx", "pub fn n()->i32{10}");
    let log = p.build(&[], 31);
    assert!(
        log.contains("1 modules reused, 2 changed") && log.contains("3 lowered"),
        "{log}"
    );
    assert_eq!(fs::read(&checkpoint).unwrap(), original);
    assert!(!p.build(&["--no-cache"], 31).contains("frontend cache"));
    p.write("src/helper.dx", helper);
    assert!(p.build(&[], 12).contains("1 lowered"));
    fs::write(&checkpoint, &original[..original.len() / 2]).unwrap();
    p.write("src/other.dx", "pub fn n()->i32{11}");
    assert!(p.build(&[], 13).contains("frontend cache save:"));
    p.run(&["clean", "src/main.dx"]);
    assert!(!checkpoint.exists());
}

#[test]
fn frontend_invalidates_declarations_dependencies_and_bad_bodies() {
    let p = Project::new("frontend-invalid");
    p.write(
        "src/main.dx",
        "import app::helper; fn main()->i32{helper::n()}",
    );
    let src = "fn a()->i32{3} fn b()->i32{4} pub fn n()->i32{a()}";
    p.write("src/helper.dx", src);
    p.build(&[], 3);
    p.write("src/helper.dx", &src.replace("{a()}", "{b()}"));
    let log = p.build(&[], 4);
    assert!(log.contains("frontend cache save:"), "{log}");
    for bad in ["true", "missing", "5+", "let x = ; 1"] {
        p.write(
            "src/helper.dx",
            &src.replace("{3}", "{9}")
                .replace("{4}", &format!("{{{bad}}}"))
                .replace("{a()}", "{b()}"),
        );
        let build = |args: &[&str]| {
            let r = p
                .cmd(&["build", "src/main.dx", "-o", "app"])
                .args(args)
                .output()
                .unwrap();
            assert!(!r.status.success());
            String::from_utf8(r.stderr).unwrap()
        };
        let log = build(&[]);
        assert!(log.contains("helper.dx:1:"), "{log}");
        assert_eq!(log, build(&["--no-cache"]));
    }
    p.write("src/helper.dx", "pub fn n()->bool{true}");
    let bad = p.cmd(&["build", "src/main.dx"]).output().unwrap();
    assert!(!bad.status.success());
    assert!(String::from_utf8_lossy(&bad.stderr).contains("main.dx:"));
    p.write(
        "src/helper.dx",
        "fn id<T:Copy>(x:T)->T{x} pub fn n()->i32{id(8)}",
    );
    assert!(p.build(&[], 8).contains("frontend cache save:"));
    p.write(
        "src/helper.dx",
        "fn id<T:Copy>(x:T)->T{x} pub fn n()->i32{id(5+4)}",
    );
    assert!(p.build(&[], 9).contains("1 lowered"));
}

#[test]
fn frontend_replays_format_literals_without_shifting_another_module() {
    let p = Project::new("frontend-format");
    p.write(
        "src/main.dx",
        r#"import app::helper; import std::io;
fn main()->i32 {io::println("start"); helper::say(); io::println("end"); 0}"#,
    );
    for (i, msg) in ["initial", "longer string", "新标题"].iter().enumerate() {
        p.write(
            "src/helper.dx",
            &format!(
                r#"import std::io;
pub fn say() {{io::println("{msg} {{}}", 42);}}"#
            ),
        );
        let log = p.build(&[], 0);
        if i > 0 {
            assert!(log.contains("1 lowered"), "{log}");
        }
        let out = Command::new(p.0.join("app")).output().unwrap();
        assert_eq!(
            String::from_utf8(out.stdout).unwrap(),
            format!("start\n{msg} 42\nend\n")
        );
    }
}

#[test]
fn shared_units_survive_relocation_reverts_and_corrupt_outputs() {
    let p = Project::new("shared");
    p.write("deox.toml", "");
    p.write("src/main.dx", PROGRAM);
    let first = p.build(&[], 42);
    if !first.contains("LLVM debug codegen") {
        return;
    }
    let base = p.0.join("cache/deox/shared-v1");
    assert!(p.run(&["cache", "stats"]).contains("Objects: 2"));
    fs::create_dir(p.0.join("clone")).unwrap();
    p.write("clone/deox.toml", "");
    p.write("clone/main.dx", PROGRAM);
    let cmd = ["build", "clone/main.dx", "--timings", "-o", "clone/app"];
    let hit = p.run(&cmd);
    assert!(
        hit.contains("global cache: 2 units reused") && hit.contains("2 reused, 0 compiled"),
        "{hit}"
    );
    assert_eq!(
        Command::new(p.0.join("clone/app")).status().unwrap().code(),
        Some(42)
    );
    p.write("src/main.dx", &PROGRAM.replace("+42", "+43"));
    p.build(&[], 43);
    p.write("src/main.dx", PROGRAM);
    let revert = p.build(&[], 42);
    assert!(revert.contains("global cache: 1 units reused"), "{revert}");
    let epoch = success(
        p.cmd(&cmd)
            .env("DEOX_CACHE_EPOCH", "another toolchain")
            .output()
            .unwrap(),
    );
    assert!(epoch.contains("0 reused, 2 compiled"), "{epoch}");
    let stats = p.run(&["cache", "stats"]);
    assert!(
        stats.contains("Actions: 5") && stats.contains("Objects: 3"),
        "{stats}"
    );
    p.run(&["clean"]);
    for e in fs::read_dir(base.join("cas")).unwrap() {
        fs::write(e.unwrap().path(), b"bad").unwrap();
    }
    assert!(p.build(&[], 42).contains("0 reused, 2 compiled"));
    p.run(&["clean"]);
    assert!(p.build(&[], 42).contains("2 reused, 0 compiled"));
}

#[test]
fn global_maintenance_is_bounded_and_preserves_unmanaged_paths() {
    let p = Project::new("retention");
    p.write("deox.toml", "");
    p.write("src/main.dx", PROGRAM);
    p.build(&[], 42);
    let stats = p.run(&["cache", "stats"]);
    let cache = p.cache();
    p.write("cache/deox/unrelated", "keep");
    fs::write(cache.join("other.dxm"), "keep").unwrap();
    let name = format!("{}.dxf", "b".repeat(64));
    std::os::unix::fs::symlink(p.0.join("src/main.dx"), cache.join(name)).unwrap();
    p.run(&["cache", "gc", "--max-size", "5GB"]);
    assert_eq!(stats, p.run(&["cache", "stats"]));
    for bad in ["-1", "MB", "18446744073709551615GiB", "123xyz"] {
        assert!(
            !p.cmd(&["cache", "gc", "--max-size", bad])
                .output()
                .unwrap()
                .status
                .success()
        );
    }
    p.run(&["cache", "gc", "--max-size", "1B"]);
    assert!(p.run(&["cache", "stats"]).contains("Total: 0 bytes"));
    p.build(&[], 42);
    p.run(&["cache", "clean"]);
    assert!(p.run(&["cache", "stats"]).contains("Total: 0 bytes"));
    assert!(cache.join("other.dxm").exists());
    assert!(p.0.join("cache/deox/unrelated").exists());
    assert!(p.0.join("src/main.dx").exists());
    assert!(p.0.join("app").exists());
}

#[test]
fn identical_worktree_can_seed_its_own_frontend_checkpoint() {
    let p = Project::new("worktree");
    let main = "import app::helper; fn main()->i32{helper::n()}";
    let helper = "pub fn n()->i32{42}";
    p.write("src/main.dx", main);
    p.write("src/helper.dx", helper);
    if !p.build(&[], 42).contains("LLVM debug codegen") {
        return;
    }
    fs::create_dir(p.0.join("other")).unwrap();
    p.write("other/main.dx", main);
    p.write("other/helper.dx", helper);
    let cmd = ["build", "other/main.dx", "--timings", "-o", "app"];
    let relocated = p.run(&cmd);
    assert!(
        relocated.contains("2 modules reused, 0 changed") && relocated.contains("0 lowered"),
        "{relocated}"
    );
    p.run(&["clean", "src"]);
    p.write("other/helper.dx", "pub fn n()->i32{43}");
    let edited = p.run(&cmd);
    assert!(edited.contains("1 modules reused, 1 changed"), "{edited}");
    assert_eq!(
        Command::new(p.0.join("app")).status().unwrap().code(),
        Some(43)
    );
}

#[test]
fn concurrent_publishers_share_objects_and_daily_gc_removes_expired_entries() {
    let p = Project::new("concurrent");
    let mut jobs = vec![];
    for id in 0..4 {
        let d = format!("dir{id}");
        fs::create_dir(p.0.join(&d)).unwrap();
        p.write(&format!("{d}/deox.toml"), "");
        p.write(&format!("{d}/main.dx"), PROGRAM);
        jobs.push(
            p.cmd(&["build", "main.dx", "-o", "app"])
                .current_dir(p.0.join(d))
                .spawn()
                .unwrap(),
        );
    }
    for (id, mut job) in jobs.into_iter().enumerate() {
        assert!(job.wait().unwrap().success());
        assert_eq!(
            Command::new(p.0.join(format!("dir{id}/app")))
                .status()
                .unwrap()
                .code(),
            Some(42)
        );
    }
    let base = p.0.join("cache/deox/shared-v1");
    if !base.exists() {
        return;
    }
    let stats = p.run(&["cache", "stats"]);
    assert!(
        stats.contains("Objects: 2") && stats.contains("Actions: 2"),
        "{stats}"
    );
    for dir in ["cas", "actions"] {
        for f in fs::read_dir(base.join(dir)).unwrap() {
            fs::File::open(f.unwrap().path())
                .unwrap()
                .set_modified(std::time::UNIX_EPOCH)
                .unwrap();
        }
    }
    fs::File::open(base.join("last-gc"))
        .unwrap()
        .set_modified(std::time::UNIX_EPOCH)
        .unwrap();
    p.write("deox.toml", "");
    p.write("src/main.dx", "fn main()->i32{42}");
    p.build(&[], 42);
    assert!(p.run(&["cache", "stats"]).contains("Objects: 1"));
}

#[test]
fn ordinary_edits_reuse_projects_with_generated_definitions() {
    for (name, code) in [
        (
            "closure",
            "fn make(x:i32)->impl Fn(i32)->i32{[x] |y:i32|{x+y}} fn main()->i32{let f=make(2);f(helper::value())}",
        ),
        (
            "frame",
            "async fn value()->i32{yield_now();helper::value()+2} fn main()->i32{let mut t=value();while !poll(&mut t){} result(&t)}",
        ),
        (
            "site",
            "#[caller_site] fn value()->i32{let site=caller_site();helper::value()+2} fn main()->i32{value()}",
        ),
        (
            "specialized",
            "#[specialize] fn two<T>()->i32{2} fn main()->i32{two::<i32>()+helper::value()}",
        ),
    ] {
        let p = Project::new(name);
        p.write("src/main.dx", &format!("import app::helper; {code}"));
        p.write("src/helper.dx", "pub fn value()->i32{40}");
        let first = p.build(&[], 42);
        p.write("src/helper.dx", "pub fn value()->i32{41}");
        let edit = p.build(&[], 43);
        if first.contains("LLVM debug codegen") {
            assert!(edit.contains("1 checked;"), "{name}: {edit}");
        }
        p.build(&["--no-cache"], 43);
    }
}

#[test]
fn grouped_ir_reuses_clean_members_and_rechecks_edits() {
    let p = Project::new("group-ir");
    p.write("src/helper.dx", "pub fn delta(x:i32)->i32{x+1}");
    let mut src = String::from("import app::helper; extern fn getpid()->i32;\n");
    for i in 0..1030 {
        src += &format!("fn f{i}(x:i32)->i32{{x+1}}\n");
    }
    src += "fn main()->i32{let p=getpid();let mut n=p;";
    for i in 0..1030 {
        src += &format!("n=f{i}(n);");
    }
    src += "helper::delta(n)-p-989}";
    p.write("src/main.dx", &src);
    let first = p.build(&[], 42);
    for n in [2, 3, 1] {
        p.write(
            "src/helper.dx",
            &format!("pub fn delta(x:i32)->i32{{x+{n}}}"),
        );
        let log = p.build(&[], 41 + n);
        if first.contains("LLVM debug codegen") {
            assert!(log.contains("IR groups skipped: 17"), "{log}");
        }
    }
    p.write("app", "corrupt");
    assert!(!p.build(&[], 42).contains("executable cache hit"));
    fs::remove_file(p.0.join("app")).unwrap();
    assert!(!p.build(&[], 42).contains("executable cache hit"));
}
