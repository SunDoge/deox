use std::{fs, path::Path, process::Command};
fn deox(backend: &str, file: &str, out: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_deox"));
    command
        .arg("build")
        .arg(file)
        .arg(format!("--backend={backend}"))
        .arg("-o")
        .arg(out);
    command
}
#[test]
fn strict_and_auto_missing_tool() {
    let dir = std::env::temp_dir().join(format!("deox-backend-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let out = dir.join("out");
    fs::write(&out, b"old").unwrap();
    for mode in ["tpde", "auto"] {
        let result = deox(mode, "../../examples/pick.dx", &out)
            .env("DEOX_TPDE_LLC", dir.join("missing"))
            .output()
            .unwrap();
        let msg = String::from_utf8_lossy(&result.stderr);
        let reason = if cfg!(all(target_arch = "x86_64", target_os = "linux")) {
            "missing"
        } else {
            "unsupported host target"
        };
        assert!(msg.contains(reason), "{msg}");
        if mode == "auto" {
            assert!(result.status.success() && msg.contains("backend fallback"));
            assert_eq!(Command::new(&out).status().unwrap().code(), Some(42))
        } else {
            assert!(!result.status.success() && !msg.contains("fallback"));
            assert_eq!(fs::read(&out).unwrap(), b"old")
        }
    }
    fs::remove_dir_all(dir).unwrap()
}

#[cfg(target_os = "macos")]
#[test]
fn single_module_uses_one_driver_without_cache() {
    let dir = std::env::temp_dir().join(format!("deox-darwin-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let out = dir.join("app");
    for opt in ["-O0", "-O2", "-Os", "-Oz"] {
        let result = deox("llvm", "../../examples/pick.dx", &out)
            .args([opt, "--no-cache", "--timings"])
            .output()
            .unwrap();
        let log = String::from_utf8_lossy(&result.stderr);
        assert!(result.status.success(), "{log}");
        assert!(log.contains("LLVM codegen + link:"), "{log}");
        assert_eq!(Command::new(&out).status().unwrap().code(), Some(42));
    }
    fs::remove_dir_all(dir).unwrap();
}

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
#[test]
fn darwin_worker_respects_deployment_overrides() {
    if option_env!("DEOX_DEBUG_WORKER").is_none() {
        return;
    }
    let dir = std::env::temp_dir().join(format!("deox darwin worker {}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let out = dir.join("app");
    let build = || {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_deox"));
        cmd.args([
            "build",
            "../../examples/pick.dx",
            "--timings",
            "--cache-dir",
        ])
        .arg(dir.join("cache"))
        .arg("-o")
        .arg(&out);
        cmd
    };
    for (override_target, expected) in [
        (false, "LLVM debug codegen"),
        (false, "executable cache hit"),
        (true, "LLVM codegen"),
    ] {
        let mut cmd = build();
        if override_target {
            cmd.env("MACOSX_DEPLOYMENT_TARGET", "13.0");
        }
        let result = cmd.output().unwrap();
        let log = String::from_utf8_lossy(&result.stderr);
        assert!(result.status.success() && log.contains(expected), "{log}");
        assert_eq!(Command::new(&out).status().unwrap().code(), Some(42));
    }
    fs::remove_dir_all(dir).unwrap();
}
