use std::{fs, process::Command};

#[test]
fn init_preserves_files_and_run_forwards_arguments_and_exit_code() {
    let dir = std::env::temp_dir().join(format!("deox-init-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let invoke = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_deox"))
            .current_dir(&dir)
            .args(args)
            .output()
            .unwrap()
    };
    assert!(invoke(&["init"]).status.success());
    let hello = invoke(&["run"]);
    assert!(hello.status.success(), "{hello:?}");
    assert_eq!(hello.stdout, b"Hello, Deox!\n");
    let src = dir.join("src/main.dx");
    let program = r#"import std::env;
import std::io;
import std::core;
fn main(argc: i32, argv: *const *const u8) -> i32 {
    let args = env::args(argc,argv);
    io::println("{} {}",core::unwrap_or(args.get(1),""),core::unwrap_or(args.get(2),""));
    42
}"#;
    fs::write(&src, program).unwrap();
    let run = invoke(&["run", "--", "--help", "hello world"]);
    assert_eq!(run.status.code(), Some(42), "{run:?}");
    assert_eq!(run.stdout, b"--help hello world\n");
    assert!(!invoke(&["init"]).status.success());
    fs::remove_file(dir.join("deox.toml")).unwrap();
    assert!(!invoke(&["init"]).status.success());
    assert_eq!(fs::read_to_string(src).unwrap(), program);
    assert!(!dir.join("deox.toml").exists());
    fs::remove_dir_all(dir).unwrap();
}
