use std::{fs, path::Path, process::Command};
fn compile(root: &Path, mode: &str, hit: bool, code: i32) {
    let dest = root.join("app");
    let result = Command::new(env!("CARGO_BIN_EXE_deox"))
        .arg("build")
        .arg(root.join("main.dx"))
        .args([mode, "--timings", "--cache-dir"])
        .arg(root.join("objects"))
        .arg("-o")
        .arg(&dest)
        .output()
        .unwrap();
    let log = String::from_utf8_lossy(&result.stderr);
    assert!(result.status.success(), "{log}");
    assert_eq!(log.contains("object cache hit"), hit, "{log}");
    assert!(log.contains("link:"), "{log}");
    assert_eq!(Command::new(dest).status().unwrap().code(), Some(code))
}
#[test]
fn object_identity_and_corruption() {
    let root = std::env::temp_dir().join(format!("dx-cache-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    let input = root.join("main.dx");
    fs::write(&input, "import app::lib;fn main()->i32{lib::value()}").unwrap();
    let lib = root.join("lib.dx");
    fs::write(&lib, "pub fn value()->i32{42}").unwrap();
    compile(&root, "-O0", false, 42);
    let bytes = fs::read(root.join("app")).unwrap();
    fs::write(&lib, "// comment\npub fn value()->i32{42}").unwrap();
    compile(&root, "-O0", true, 42);
    assert_eq!(bytes, fs::read(root.join("app")).unwrap());
    compile(&root, "-O0", true, 42);
    for file in fs::read_dir(root.join("objects")).unwrap() {
        let path = file.unwrap().path();
        if path.extension().unwrap() == "dxi" {
            fs::write(path, b"bad index").unwrap();
        }
    }
    compile(&root, "-O0", true, 42);
    let key = fs::read_dir(root.join("objects"))
        .unwrap()
        .find(|f| f.as_ref().unwrap().path().extension().unwrap() == "dxo")
        .unwrap()
        .unwrap()
        .path();
    let mut data = fs::read(&key).unwrap();
    *data.last_mut().unwrap() ^= 1;
    fs::write(&key, data).unwrap();
    compile(&root, "-O0", false, 42);
    compile(&root, "-O2", false, 42);
    compile(&root, "-O2", true, 42);
    fs::write(&lib, "pub fn value()->i32{41}").unwrap();
    compile(&root, "-O0", false, 41);
    fs::write(&lib, "pub fn value()->i32{missing}").unwrap();
    let r = Command::new(env!("CARGO_BIN_EXE_deox"))
        .arg("build")
        .arg(input)
        .arg("--cache-dir")
        .arg(root.join("objects"))
        .arg("-o")
        .arg(root.join("app"))
        .output()
        .unwrap();
    assert!(!r.status.success() && String::from_utf8_lossy(&r.stderr).contains("E0102"));
    assert_eq!(
        Command::new(root.join("app")).status().unwrap().code(),
        Some(41)
    );
    fs::remove_dir_all(root).unwrap()
}

#[test]
fn source_index_tracks_package_ownership() {
    let root = std::env::temp_dir().join(format!("dx-cache-owner-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    let src = root.join("main.dx");
    fs::create_dir_all(root.join("vendor")).unwrap();
    fs::write(
        root.join("deox.toml"),
        r#"[dependencies]
other={path="vendor"}"#,
    )
    .unwrap();
    fs::write(root.join("vendor/deox.toml"), "").unwrap();
    fs::write(
        root.join("vendor/lib.dx"),
        "pub trait Count{} pub struct X{}",
    )
    .unwrap();
    let body = "impl other::Count for other::X{} fn main()->i32{42}";
    fs::write(root.join("lib.dx"), "pub trait Count{} pub struct X{}").unwrap();
    fs::write(&src, format!("import app::lib as other;{body}")).unwrap();
    compile(&root, "-O0", false, 42);
    let build = || {
        Command::new(env!("CARGO_BIN_EXE_deox"))
            .arg("build")
            .arg(&src)
            .args(["--timings", "--cache-dir"])
            .arg(root.join("objects"))
            .arg("-o")
            .arg(root.join("app"))
            .output()
            .unwrap()
    };
    let r = build();
    assert!(r.status.success());
    assert!(String::from_utf8_lossy(&r.stderr).contains("source + object cache hit"));
    fs::write(&src, format!("import other;{body}")).unwrap();
    let r = build();
    assert!(!r.status.success() && String::from_utf8_lossy(&r.stderr).contains("orphan"));
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn alias_mapping_participates_in_source_cache() {
    let root = std::env::temp_dir().join(format!("dx-cache-alias-{}", std::process::id()));
    fs::create_dir_all(&root).unwrap();
    fs::write(root.join("a.dx"), "pub fn value()->i32{40}").unwrap();
    fs::write(root.join("b.dx"), "pub fn value()->i32{2}").unwrap();
    for (first, second, answer) in [("x", "y", 38), ("y", "x", 218)] {
        // Only the bindings change. Both files retain the same load order.
        fs::write(root.join("main.dx"),format!("import app::a as {first};import app::b as {second};fn main()->i32{{x::value()-y::value()}}")).unwrap();
        compile(&root, "-O0", false, answer);
    }
    fs::remove_dir_all(root).unwrap();
}
