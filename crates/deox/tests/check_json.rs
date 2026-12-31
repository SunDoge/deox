use serde_json::{Value, json};
use std::{fs, process::Command};

#[test]
fn editor_report_tracks_files_ranges_warnings_and_exit_status() {
    let root = std::env::temp_dir().join(format!("deox-json-check-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    let file = root.join("main.dx");
    let check = |args: &[&str], success: bool| {
        let result = Command::new(env!("CARGO_BIN_EXE_deox"))
            .current_dir(&root)
            .args(["check", "main.dx", "--json"])
            .args(args)
            .output()
            .unwrap();
        assert_eq!(result.status.success(), success, "{result:?}");
        assert!(result.stderr.is_empty(), "{result:?}");
        let report: Value = serde_json::from_slice(&result.stdout).unwrap();
        assert_eq!(report["success"], success);
        report["diagnostics"].clone()
    };
    assert_eq!(check(&[], false)[0]["range"], Value::Null);
    fs::write(&file, "fn main()->i32{42}").unwrap();
    assert_eq!(check(&[], true), json!([]));
    fs::write(&file, "import app::other; fn main()->i32{other::value()}").unwrap();
    fs::write(root.join("other.dx"), "pub fn value()->i32 {\r\n  😀\r\n}").unwrap();
    let errors = check(&[], false);
    assert!(
        errors[0]["path"].as_str().unwrap().ends_with("other.dx"),
        "{errors}"
    );
    assert_eq!(errors[0]["code"], "E0001");
    assert_eq!(errors[0]["severity"], "error");
    assert_eq!(
        errors[0]["range"],
        json!({"start":{"line":1,"character":2},"end":{"line":1,"character":4}})
    );
    fs::write(&file, "import app::other\nfn main()->i32{0}").unwrap();
    let errors = check(&[], false);
    assert_eq!(errors[0]["code"], "E0506");
    assert_eq!(errors[0]["range"]["start"], errors[0]["range"]["end"]);
    fs::write(&file, "fn main()->i32{let s=\"测试😀\"; missing}").unwrap();
    let errors = check(&[], false);
    let start = "fn main()->i32{let s=\"测试😀\"; ".encode_utf16().count();
    assert_eq!(errors[0]["range"]["start"]["character"], start, "{errors}");
    fs::write(&file, "fn main()->i32{let a=&(1+1);let b=&(2+2);0}").unwrap();
    let warnings = check(&[], true);
    assert_eq!(warnings.as_array().unwrap().len(), 2);
    assert_eq!(warnings[0]["severity"], "warning");
    assert_eq!(warnings[0]["code"], "W0302");
    assert_eq!(check(&["--strict"], false), warnings);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn stdin_checks_unsaved_entry_with_disk_imports() {
    use std::{io::Write, process::Stdio};
    let root = std::env::temp_dir().join(format!("deox-stdin-check-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    let file = root.join("main.dx");
    fs::write(&file, "incomplete").unwrap();
    fs::write(root.join("helper.dx"), "pub fn value()->i32{42}").unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_deox"))
        .args(["check", "--stdin", "--json"])
        .arg(&file)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(b"import app::helper; fn main()->i32{helper::value()}")
        .unwrap();
    let result = child.wait_with_output().unwrap();
    assert!(result.status.success(), "{result:?}");
    assert_eq!(fs::read_to_string(file).unwrap(), "incomplete");
    fs::remove_dir_all(root).unwrap();
}
