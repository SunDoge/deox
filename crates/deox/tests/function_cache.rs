//! Exercise the actual LLVM worker, archive symbol index and final link.
use std::{
    fs,
    path::PathBuf,
    process::{Command, Output},
};

struct Project(PathBuf);

impl Project {
    fn new(label: &str) -> Option<Self> {
        let root = std::env::temp_dir().join(format!("deox-units-{label}-{}", std::process::id()));
        fs::create_dir_all(&root).unwrap();
        let p = Self(root);
        p.write("probe.dx", "fn main()->i32{42}");
        let test = p.build("probe.dx", "exe", "probe");
        if String::from_utf8_lossy(&test.stderr).contains("native Pixi debug backend") {
            return None;
        }
        success(test);
        Some(p)
    }
    fn write(&self, file: &str, source: &str) {
        fs::write(self.0.join(file), source).unwrap();
    }
    fn build(&self, src: &str, format: &str, dest: &str) -> Output {
        Command::new(env!("CARGO_BIN_EXE_deox"))
            .current_dir(&self.0)
            .env_remove("LD_LIBRARY_PATH")
            .args([
                "build",
                src,
                "--timings",
                "--function-cache",
                "--cache-dir",
                "cache",
                "--emit",
                format,
                "-o",
                dest,
            ])
            .output()
            .unwrap()
    }
    fn run(&self, libs: &[&str], expected: i32) {
        success(
            Command::new("clang")
                .current_dir(&self.0)
                .arg("main.c")
                .args(libs)
                .args(["-o", "run"])
                .output()
                .unwrap(),
        );
        assert_eq!(
            Command::new(self.0.join("run")).status().unwrap().code(),
            Some(expected)
        );
    }
}
fn success(output: Output) -> String {
    let log = String::from_utf8(output.stderr).unwrap();
    assert!(output.status.success(), "{log}");
    log
}
impl Drop for Project {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap()
    }
}

#[test]
fn separate_libraries_keep_private_symbols_and_public_exports() {
    let Some(p) = Project::new("symbols") else {
        return;
    };
    p.write(
        "main.c",
        "int left(int); int right(int); int main(void) { return left(1)+right(2); }",
    );
    for (name, value, format, output) in [
        ("left", 20, "staticlib", "left.a"),
        ("right", 19, "obj", "right.o"),
    ] {
        let file = format!("{name}.dx");
        let source = format!(
            "fn helper(x:i32)->i32{{x+{value}}} #[export] fn {name}(x:i32)->i32{{helper(x)}}"
        );
        p.write(&file, &source);
        let log = success(p.build(&file, format, output));
        assert!(log.contains("0 reused, 2 compiled"), "{log}");
        let hit = success(p.build(&file, format, output));
        assert!(hit.contains("source + object cache hit"), "{hit}");
    }
    p.run(&["left.a", "right.o"], 42);
    p.write(
        "left.dx",
        "fn helper(x:i32)->i32{x+21} #[export] fn left(x:i32)->i32{helper(x)}",
    );
    let log = success(p.build("left.dx", "staticlib", "left.a"));
    assert!(log.contains("1 reused, 1 compiled"), "{log}");
    p.run(&["left.a", "right.o"], 43);
    p.write("left.dx", "fn main()->i32{0}");
    assert!(!p.build("left.dx", "staticlib", "left.a").status.success());
    p.run(&["left.a", "right.o"], 43);
}

#[test]
fn incremental_archive_matches_a_clean_build_even_when_symbols_change() {
    let Some(p) = Project::new("archive") else {
        return;
    };
    let library = "#[export] fn before(x:i32)->i32{x+1} #[export] fn other(x:i32)->i32{x+3}";
    let edited = library.replace("x+1", "x+2");
    let renamed = edited.replace("before", "change");
    for (i, src) in [library, &edited, &renamed].iter().enumerate() {
        p.write("source.dx", src);
        let cold = format!("clean{i}.dx");
        p.write(&cold, src);
        success(p.build("source.dx", "staticlib", "incremental.a"));
        success(p.build(&cold, "staticlib", "clean.a"));
        assert_eq!(
            fs::read(p.0.join("incremental.a")).unwrap(),
            fs::read(p.0.join("clean.a")).unwrap(),
        );
    }
    p.write(
        "main.c",
        "int change(int); int main(void) { return change(40); }",
    );
    p.run(&["incremental.a"], 42);
}

#[test]
fn edits_only_invalidate_transitive_layout_and_declaration_users() {
    let Some(p) = Project::new("layout") else {
        return;
    };
    let original = r#"
        struct Inner { x:i32, y:i32 }
        impl Copy for Inner {}
        struct Outer { item:Inner }
        impl Copy for Outer {}
        fn member(input:Outer)->i32 { input.item.y }
        #[export] fn left(x:i32)->i32 { member(Outer(Inner(5,x))) }
        #[export] fn unrelated(x:i32)->i32 { x+1 }
    "#;
    p.write(
        "main.c",
        "int left(int); int main(void) { return left(42); }",
    );
    let check = |src: &str, expect: &str| {
        p.write("lib.dx", src);
        let log = success(p.build("lib.dx", "staticlib", "lib.a"));
        assert!(log.contains(expect), "{log}");
        p.run(&["lib.a"], 42)
    };
    check(original, "0 reused, 3 compiled");
    let changed = original.replace("x:i32, y:i32", "x:u64, y:i32");
    check(&changed, "1 reused, 2 compiled");
    let extra = format!("struct Extra {{x:i32}} {changed}");
    check(&extra, "3 reused, 0 compiled");
    let external = format!(
        "extern fn getpid()->i32; {}",
        extra.replace("x+1", "x+getpid()")
    );
    check(&external, "2 reused, 1 compiled");
    check(&external, "source + object cache hit");
}

#[test]
fn testing_uses_its_own_snapshot_and_recompiles_the_changed_body() {
    let Some(p) = Project::new("tests") else {
        return;
    };
    let source = r#"
        extern fn getpid()->i32;
        fn value(x:i32)->i32{x+1}
        fn main()->i32{42}
        #[test] fn one(){let n=getpid();assert(value(n)>n)}
        #[test] fn two(){assert(build::test)}
    "#;
    let run = || {
        success(
            Command::new(env!("CARGO_BIN_EXE_deox"))
                .current_dir(&p.0)
                .env_remove("LD_LIBRARY_PATH")
                .args([
                    "test",
                    "suite.dx",
                    "--timings",
                    "--cache-dir",
                    "cache",
                    "--function-cache",
                ])
                .output()
                .unwrap(),
        )
    };
    p.write("suite.dx", source);
    let first = run();
    assert!(first.contains("0 reused, 4 compiled"), "{first}");
    success(p.build("suite.dx", "exe", "program"));
    assert!(run().contains("source + object cache hit"));
    p.write("suite.dx", &source.replace("x+1", "x+2"));
    let changed = run();
    assert!(changed.contains("3 reused, 1 compiled"), "{changed}");
}

#[test]
fn a_damaged_pack_is_a_miss_and_a_failed_build_preserves_the_previous_output() {
    let Some(p) = Project::new("damaged") else {
        return;
    };
    let src = r#"extern fn getpid()->i32; fn value(x:i32)->i32{x+42} fn main()->i32{let n=getpid();value(n)-n}"#;
    let build = || p.build("main.dx", "exe", "app");
    p.write("main.dx", src);
    success(build());
    for file in fs::read_dir(p.0.join("cache")).unwrap() {
        let path = file.unwrap().path();
        if path.extension().unwrap() == "dxf" {
            let mut bytes = fs::read(&path).unwrap();
            *bytes.last_mut().unwrap() ^= 1;
            fs::write(path, bytes).unwrap();
        }
    }
    let repaired = success(build());
    assert!(repaired.contains("0 reused, 2 compiled"), "{repaired}");
    p.write("main.dx", &src.replace("x+42", "unknown"));
    assert!(!build().status.success());
    assert_eq!(
        Command::new(p.0.join("app")).status().unwrap().code(),
        Some(42)
    );
    p.write("main.dx", src);
    let restored = success(build());
    assert!(restored.contains("source + object cache hit"), "{restored}");
}
