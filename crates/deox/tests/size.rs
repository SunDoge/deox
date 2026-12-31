use std::process::Command;

fn driver() -> Command {
    Command::new(env!("CARGO_BIN_EXE_deox"))
}

#[test]
fn rejects_conflicting_groups_and_non_objects() {
    for args in [
        vec!["size", "Cargo.toml"],
        vec!["size", "Cargo.toml", "--by-module", "--by-function"],
    ] {
        let result = driver().args(&args).output().unwrap();
        assert!(!result.status.success());
        let err = String::from_utf8_lossy(&result.stderr);
        assert!(
            err.contains(if args.len() > 2 {
                "choose one grouping"
            } else {
                "Cargo.toml"
            }),
            "{err}"
        );
    }
}

#[cfg(target_os = "linux")]
#[test]
fn reports_sections_and_deox_symbol_groups() {
    let file = std::env::temp_dir().join(format!("deox-size-{}", std::process::id()));
    assert!(
        driver()
            .args([
                "build",
                "../../examples/json_stream.dx",
                "--std-dir",
                "../../lib",
                "--no-cache",
                "-o"
            ])
            .arg(&file)
            .status()
            .unwrap()
            .success()
    );
    let bytes = std::fs::metadata(&file).unwrap().len();
    for (opts, needle) in [
        (None, ".text"),
        (Some("--by-function"), "  main\n"),
        (Some("--by-module"), "std::encoding::json"),
        (Some("--by-generic"), "std::serde::read"),
    ] {
        let result = driver().arg("size").arg(&file).args(opts).output().unwrap();
        assert!(result.status.success());
        let output = String::from_utf8(result.stdout).unwrap();
        assert!(
            output.contains(&format!("File: {bytes} bytes")) && output.contains(needle),
            "{output}"
        );
    }
    std::fs::remove_file(file).unwrap();
}
