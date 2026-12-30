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
        assert!(msg.contains("missing"), "{msg}");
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
