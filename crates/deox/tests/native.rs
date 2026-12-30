use std::{fs, path::Path, process::Command};
fn build(src: &Path, dest: &Path, opt: &str) -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_deox"));
    c.arg("build").arg(src).arg(opt).arg("-o").arg(dest);
    c
}
#[test]
fn native_o0_o2() {
    let dir = std::env::temp_dir().join(format!("deox-run-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let out = dir.join("program");
    let inputs = fs::read_dir("../../tests/run")
        .unwrap()
        .map(|e| e.unwrap().path())
        .chain([Path::new("../../examples/pick.dx").into()]);
    for input in inputs {
        for opt in ["-O0", "-O2"] {
            assert!(
                build(&input, &out, opt).status().unwrap().success(),
                "{input:?} {opt}"
            );
            assert_eq!(
                Command::new(&out).status().unwrap().code(),
                Some(42),
                "{input:?} {opt}"
            );
            fs::remove_file(&out).unwrap();
        }
    }
    fs::remove_dir_all(dir).unwrap();
}
#[test]
fn failed_build_preserves_output() {
    let dir = std::env::temp_dir().join(format!("deox-fail-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let out = dir.join("program");
    for input in fs::read_dir("../../tests/fail").unwrap() {
        let result = build(&input.unwrap().path(), &out, "-O0").output().unwrap();
        assert_eq!(result.status.code(), Some(1));
        assert!(!out.exists());
        assert!(String::from_utf8_lossy(&result.stderr).contains(": E0"));
    }
    fs::write(&out, "prior").unwrap();
    for input in ["../../tests/fail/name.dx", "../../examples/pick.dx"] {
        let result = build(Path::new(input), &out, "-O0")
            .env("PATH", &dir)
            .output()
            .unwrap();
        assert_eq!(result.status.code(), Some(1));
        assert_eq!(fs::read_to_string(&out).unwrap(), "prior");
    }
    fs::remove_dir_all(dir).unwrap();
}
