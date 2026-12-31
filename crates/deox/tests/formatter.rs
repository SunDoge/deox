use std::{
    fs,
    io::Write,
    process::{Command, Stdio},
};

fn fmt() -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_deox"));
    cmd.arg("fmt");
    cmd
}

#[test]
fn stdin_is_a_filter() {
    let mut child = fmt()
        .arg("--stdin")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all("#[trailing]fn x<T>(a:*mut T)->i32{let b=[]||{1}; // 示例\r\nb()>>1}".as_bytes())
        .unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success());
    assert_eq!(
        String::from_utf8(out.stdout).unwrap(),
        "#[trailing]\nfn x<T>(a: *mut T) -> i32 {\n    let b = [] || { 1 }; // 示例\n    b() >> 1\n}\n"
    );
    assert!(
        !fmt()
            .args(["--stdin", "--check"])
            .output()
            .unwrap()
            .status
            .success()
    );
}

#[test]
fn check_and_invalid_inputs_leave_files_untouched() {
    let dir = std::env::temp_dir().join(format!("deox-fmt-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    for name in [".git", "target", "vendor", "node_modules", "src"] {
        fs::create_dir(dir.join(name)).unwrap();
        fs::write(dir.join(name).join("x.dx"), "fn x(){}").unwrap();
    }
    let run = |args: &[&str]| fmt().args(args).current_dir(&dir).output().unwrap();
    let check = run(&["--check"]);
    assert!(!check.status.success());
    assert_eq!(
        String::from_utf8(check.stdout).unwrap().trim(),
        "./src/x.dx"
    );
    let file = dir.join("src/x.dx");
    assert_eq!(fs::read_to_string(&file).unwrap(), "fn x(){}");
    let bad = dir.join("z.dx");
    fs::write(&bad, "fn z(){").unwrap();
    let invalid = run(&[]);
    assert!(!invalid.status.success());
    assert!(String::from_utf8_lossy(&invalid.stderr).contains("z.dx:1:7"));
    assert_eq!(fs::read_to_string(&file).unwrap(), "fn x(){}");
    fs::remove_file(bad).unwrap();
    assert!(run(&[".", "src/x.dx"]).status.success());
    assert_eq!(fs::read_to_string(file).unwrap(), "fn x() {}\n");
    assert!(run(&["--check"]).status.success());
    fs::remove_dir_all(dir).unwrap();
}
