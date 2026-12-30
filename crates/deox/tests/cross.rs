use std::{fs, process::Command};
const DX: &str = env!("CARGO_BIN_EXE_deox");

#[test]
fn target_ir_matches_c_abi_without_running_zig() {
    for (target, triple, ret, flag, sum) in [
        (
            "aarch64-unknown-linux-gnu",
            "aarch64-unknown-linux-gnu",
            "i8",
            "i1",
            "i32",
        ),
        (
            "riscv64-linux-musl",
            "riscv64-unknown-linux-musl",
            "zeroext i8",
            "i1 zeroext",
            "signext i32",
        ),
        (
            "x86_64-windows-gnu",
            "x86_64-w64-windows-gnu",
            "i8",
            "i1 zeroext",
            "i32",
        ),
        (
            "aarch64-apple-darwin",
            "arm64-apple-macosx",
            "zeroext i8",
            "i1 zeroext",
            "i32",
        ),
    ] {
        let result = Command::new(DX)
            .env("DEOX_ZIG", "missing-tool")
            .args([
                "build",
                "../../examples/ffi/math.dx",
                "--emit=llvm-ir",
                "--target",
                target,
            ])
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        let ir = String::from_utf8(result.stdout).unwrap();
        assert!(ir.starts_with(&format!("target triple = \"{triple}\"")));
        assert!(ir.contains(&format!(
            "define {ret} @dx_first(ptr %data0, i64 %len0, {flag} %a1)"
        )));
        assert!(ir.contains(&format!("declare {sum} @rust_sum(ptr, i64)")));
    }
}

#[test]
fn no_silent_host_fallback() {
    let root = std::env::temp_dir().join(format!("deox-cross-errors-{}", std::process::id()));
    fs::create_dir_all(&root).unwrap();
    let dest = root.join("app");
    fs::write(&dest, b"unchanged").unwrap();
    for (args, msg) in [
        (&["--target", "i386-linux-musl"][..], "unsupported target"),
        (
            &["--target", "aarch64-linux-musl", "--backend=tpde"],
            "TPDE",
        ),
        (
            &["--target=aarch64-linux-musl", "--sanitize=all"],
            "--sanitize",
        ),
        (&["--target", "aarch64-linux-musl"], "DEOX_ZIG"),
    ] {
        let result = Command::new(DX)
            .env("DEOX_ZIG", root.join("no-zig"))
            .args(["build", "../../examples/pick.dx", "-o"])
            .arg(&dest)
            .args(args)
            .output()
            .unwrap();
        let err = String::from_utf8_lossy(&result.stderr);
        assert!(!result.status.success() && err.contains(msg), "{err}");
        assert_eq!(fs::read(&dest).unwrap(), b"unchanged");
    }
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn zig_cache_isolated_by_target_and_optimization() {
    let dir = std::env::temp_dir().join(format!("deox-zig-cache-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let object = dir.join("app.o");
    for (target, opt, machine, hit) in [
        ("aarch64-linux-musl", "-O0", 183, false),
        ("aarch64-unknown-linux-musl", "-O0", 183, true),
        ("x86_64-linux-musl", "-O0", 62, false),
        ("aarch64-linux-gnu", "-O0", 183, false),
        ("aarch64-linux-musl", "-O2", 183, false),
        ("aarch64-linux-musl", "-O0", 183, true),
    ] {
        let out = Command::new(DX)
            .args([
                "build",
                "../../examples/pick.dx",
                "--target",
                target,
                opt,
                "--timings",
                "--emit=obj",
                "--cache-dir",
            ])
            .arg(&dir)
            .arg("-o")
            .arg(&object)
            .output()
            .unwrap();
        let log = String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "{log}");
        assert_eq!(log.contains("object cache hit"), hit, "{log}");
        let bytes = fs::read(&object).unwrap();
        assert_eq!(&bytes[..6], b"\x7fELF\x02\x01");
        assert_eq!(&bytes[18..20], &[machine, 0]);
    }
    fs::remove_dir_all(dir).unwrap();
}
