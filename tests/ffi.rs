use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};
const DX: &str = env!("CARGO_BIN_EXE_deox");
fn temp(label: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!("dx-ffi-{label}-{}", std::process::id()));
    fs::create_dir_all(&root).unwrap();
    root
}
fn run(root: &Path, bin: &str, args: &[&str], expected: i32) {
    let result = Command::new(bin)
        .env("OUT_DIR", root)
        .current_dir(root)
        .args(args)
        .output()
        .unwrap();
    assert_eq!(
        result.status.code(),
        Some(expected),
        "{bin} {args:?}: {}",
        String::from_utf8_lossy(&result.stderr)
    );
}
#[test]
fn rust_calls_deox_and_deox_calls_back() {
    let root = temp("host");
    fs::write(
        root.join("math.dx"),
        include_str!("../examples/ffi/math.dx"),
    )
    .unwrap();
    fs::write(
        root.join("host.rs"),
        include_str!("../examples/ffi/host.rs"),
    )
    .unwrap();
    run(&root, DX, &["check", "math.dx", "--strict"], 0);
    run(
        &root,
        DX,
        &["build", "math.dx", "--emit=rust", "-o", "bindings.rs"],
        0,
    );
    for (opt, emit, file, link) in [
        ("-O0", "--emit=obj", "math.o", "link-arg=math.o"),
        ("-O2", "--emit=staticlib", "libmath.a", "link-arg=libmath.a"),
    ] {
        run(&root, DX, &["build", "math.dx", opt, emit, "-o", file], 0);
        run(
            &root,
            "rustc",
            &["--edition=2024", "host.rs", "-C", link, "-o", "host"],
            0,
        );
        run(&root, "./host", &[], 0);
    }
    run(&root, DX, &["build", "math.dx"], 1);
    fs::remove_dir_all(root).unwrap();
}
#[test]
fn deox_relinks_changed_rust_staticlib() {
    let root = temp("client");
    fs::write(
        root.join("client.dx"),
        include_str!("../examples/ffi/client.dx"),
    )
    .unwrap();
    let src = include_str!("../examples/ffi/provider.rs");
    for (value, status) in [("255", 42), ("123", 0)] {
        fs::write(root.join("provider.rs"), src.replace("255", value)).unwrap();
        run(
            &root,
            "rustc",
            &[
                "--edition=2024",
                "--crate-type=staticlib",
                "provider.rs",
                "-o",
                "libprovider.a",
            ],
            0,
        );
        for opt in ["-O0", "-O2"] {
            run(
                &root,
                DX,
                &[
                    "build",
                    "client.dx",
                    opt,
                    "--cache-dir",
                    "cache",
                    "--link",
                    "libprovider.a",
                    "-o",
                    "client",
                ],
                0,
            );
            run(&root, "./client", &[], status);
        }
    }
    fs::remove_dir_all(root).unwrap();
}
#[test]
fn rejects_nonportable_interfaces() {
    for src in [
        "struct A{x:i32} #[export] fn bad(a:&A)->i32{a.x}",
        "#[repr(C)] struct A{x:i32} #[export] fn bad(a:A)->i32{a.x}",
        "#[repr(C)] struct A{x:&[u8]} fn main()->i32{0}",
        "#[export] fn bad<T>(x:T)->T{x}",
        "extern fn bad()->&[i32]; fn main()->i32{0}",
        "#[export] fn main()->i32{0}",
    ] {
        let msg =
            deox::check_source(src, "ffi.dx", &mut deox::Timer::new(false), false).unwrap_err();
        assert!(msg.contains("E0504"), "{msg}");
    }
}
#[test]
fn cli_accepts_repeated_link_and_reports_choices() {
    let root = temp("cli");
    fs::write(
        root.join("app.dx"),
        "extern fn a()->i32;extern fn b()->i32;fn main()->i32{a()+b()}",
    )
    .unwrap();
    for name in ["a", "b"] {
        fs::write(
            root.join(format!("{name}.c")),
            format!("int {name}(void){{return 21;}}"),
        )
        .unwrap();
        run(&root, "clang", &["-c", &format!("{name}.c")], 0);
    }
    run(
        &root,
        DX,
        &["build", "app.dx", "--link=a.o", "--link", "b.o"],
        0,
    );
    run(&root, "./a.out", &[], 42);
    let result = Command::new(DX).args(["build", "--help"]).output().unwrap();
    assert!(String::from_utf8_lossy(&result.stdout).contains("staticlib"));
    fs::remove_dir_all(root).unwrap();
}
