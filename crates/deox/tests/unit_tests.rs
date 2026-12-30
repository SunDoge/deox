use std::{fs, path::PathBuf, process::Command};

struct Project(PathBuf);
impl Project {
    fn new(label: &str, src: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("dx-unit-{label}-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        fs::write(dir.join("suite.dx"), src).unwrap();
        Self(dir)
    }
    fn run(&self, args: &[&str], pass: bool) -> String {
        let out = Command::new(env!("CARGO_BIN_EXE_deox"))
            .current_dir(&self.0)
            .args(args)
            .output()
            .unwrap();
        let log = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        assert_eq!(out.status.success(), pass, "{args:?}: {log}");
        log
    }
}
impl Drop for Project {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn isolate_failures_and_skip_application_main() {
    let p = Project::new(
        "fail",
        "fn main()->i32{assert(false);42}
#[test] fn before(){assert(true)}
#[test] fn fail(){assert(false)}
#[test] fn after()->(){assert(build::test)}",
    );
    let log = p.run(&["test", "suite.dx"], false);
    for fragment in [
        "before ... ok",
        "fail ... FAILED",
        "after ... ok",
        "assertion failed at suite.dx:3:",
        "2 passed, 1 failed",
    ] {
        assert!(log.contains(fragment), "{log}");
    }
    let log = p.run(
        &["test", "suite.dx", "--filter", "after", "--sanitize", "all"],
        true,
    );
    assert!(log.contains("1 passed, 0 failed, 2 filtered out"), "{log}");
    assert!(
        p.run(&["test", "suite.dx", "--filter", "absent"], false)
            .contains("no matching")
    );
}

#[test]
fn discover_same_named_tests_in_local_modules_only() {
    let p = Project::new(
        "modules",
        r#"
import app::child;
import vendor;
fn private()->i32 {vendor::value()}
#[test] fn same(){assert(private()==42)}
comptime if build::release { #[test] fn release_only(){assert(build::release)} }
"#,
    );
    fs::write(
        p.0.join("child.dx"),
        "fn private()->i32{1} #[test] fn same(){assert(private()==1)}",
    )
    .unwrap();
    fs::write(
        p.0.join("deox.toml"),
        "[dependencies]\nvendor={path='vendor'}",
    )
    .unwrap();
    fs::create_dir(p.0.join("vendor")).unwrap();
    fs::write(p.0.join("vendor/deox.toml"), "").unwrap();
    fs::write(
        p.0.join("vendor/lib.dx"),
        "pub fn value()->i32{42} #[test] fn vendor_only(){assert(false)}",
    )
    .unwrap();
    let list = p.run(&["test", "suite.dx", "--list"], true);
    assert!(
        list.contains("suite.dx::same")
            && list.contains("child.dx::same")
            && list.lines().count() == 2,
        "{list}"
    );
    let log = p.run(&["test", "suite.dx", "--profile", "release"], true);
    assert!(log.contains("3 passed, 0 failed"), "{log}");
}

#[test]
fn production_skips_test_imports_and_bodies() {
    let p = Project::new(
        "prune",
        r#"
import app::missing;
comptime if build::test {import app::more;}
#[test] fn disabled(){missing::bad();more::bad()}
fn main()->i32{if build::test {0} else {42}}
"#,
    );
    let ir = p.run(&["build", "suite.dx", "--emit", "llvm-ir", "-O2"], true);
    assert!(ir.contains("ret i32 42") && !ir.contains("disabled") && !ir.contains("@atoi"));
    assert!(p.run(&["test", "suite.dx"], false).contains("missing.dx"));
}

#[test]
fn rejects_invalid_test_signatures_and_checks_test_bodies() {
    let p = Project::new("bad", "");
    for decl in [
        "fn f(a:i32){}",
        "fn f()->i32{0}",
        "fn f<T>(){}",
        "fn main(){}",
        "async fn f(){}",
    ] {
        fs::write(p.0.join("suite.dx"), format!("#[test] {decl}")).unwrap();
        assert!(
            p.run(&["test", "suite.dx"], false).contains("E1201"),
            "{decl}"
        );
    }
    fs::write(p.0.join("suite.dx"), "#[test] fn f(){missing()}").unwrap();
    assert!(p.run(&["test", "suite.dx"], false).contains("E0102"));
}

#[test]
fn standard_library_can_test_itself() {
    let p = Project::new("std", include_str!("../../../lib/collections.dx"));
    let log = p.run(&["test", "suite.dx"], true);
    assert!(log.contains("3 passed, 0 failed"), "{log}");
}
