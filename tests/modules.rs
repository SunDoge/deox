use deox::{Timer, compile};
use std::{fs, process::Command};
fn run(label: &str, src: &str, trace: &str) {
    let dir = std::env::temp_dir().join(format!("dx-mod-{label}-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let input = dir.join("test.dx");
    let exe = dir.join("test");
    fs::write(&input, src).unwrap();
    for opt in ["-O0", "-O2"] {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_deox"));
        cmd.arg("build").arg(&input).args([opt, "-o"]).arg(&exe);
        if !trace.is_empty() {
            cmd.arg("--test-trace");
        }
        assert!(cmd.status().unwrap().success());
        let output = Command::new(&exe).output().unwrap();
        assert_eq!(output.status.code(), Some(42));
        assert_eq!(String::from_utf8(output.stdout).unwrap(), trace)
    }
    fs::remove_dir_all(dir).unwrap()
}
#[test]
fn tokens_and_container() {
    run("tokens", include_str!("../examples/tokens.dx"), "");
    run(
        "stack",
        r#"
 mod stack;
 fn main()->i32{
 let mut s=stack()
 let z=unwrap_or((&mut s).pop(),0)
 (&mut s).push(40)
 (&mut s).push(2)
 z+unwrap_or((&mut s).pop(),0)+unwrap_or((&mut s).pop(),0)
 }
 "#,
        "",
    )
}
#[test]
fn payloads() {
    run(
        "active",
        r#"
 struct R {n:i32}
 impl Drop for R {fn drop(self){trace(self.n)}}
 enum Item {Empty, Good(R), Bad(R)}
 fn read(i:Item)->i32{
 match i {Good(ref r)=>r.n, Bad(_)=>0, Empty=>0}
 }
 fn main()->i32{read(Item::Empty())+read(Item::Bad(R(7)))+read(Item::Good(R(42)))}
 "#,
        "7\n42\n",
    )
}
#[test]
fn diagnostics() {
    for (s, code) in [
        ("enum E{A,B} fn main()->i32{match E::A(){A=>0}}", "E0502"),
        ("enum E{A} fn main()->i32{match E::A(){A=>0,A=>1}}", "E0501"),
        (
            "struct R{} enum E{A(R)} fn main()->i32{match E::A(R()){A(x)=>0}}",
            "E0503",
        ),
        (
            "struct R{} extern fn bad(x:R)->i32;fn main()->i32{0}",
            "E0504",
        ),
    ] {
        assert!(
            compile(s, "case.dx", false, &mut Timer::new(false))
                .unwrap_err()
                .contains(code)
        )
    }
}
#[test]
fn dependencies() {
    let root = std::env::temp_dir().join(format!("dx-imports-{}", std::process::id()));
    fs::create_dir_all(&root).unwrap();
    let path = root.join("entry.dx");
    let build = |src: &str| compile(src, path.to_str().unwrap(), false, &mut Timer::new(false));
    fs::write(root.join("lib.dx"), "trait Count{} struct X{}").unwrap();
    let body = "impl Count for X{} fn main()->i32{0}";
    assert!(build(&format!("mod lib;{body}")).is_ok());
    assert!(
        build(&format!("dep lib;{body}"))
            .unwrap_err()
            .contains("orphan")
    );
    fs::write(
        root.join("lib.dx"),
        "trait Count{} struct X{} impl Count for X{}",
    )
    .unwrap();
    assert!(
        build(&format!("dep lib;{body}"))
            .unwrap_err()
            .contains("conflicting")
    );
    fs::write(root.join("lib.dx"), "mod lib;").unwrap();
    assert!(
        build("mod lib; fn main()->i32{0}")
            .unwrap_err()
            .contains("cycle")
    );
    fs::write(root.join("lib.dx"), "fn bad()->i32{\n missing\n}").unwrap();
    assert!(
        build("mod lib; fn main()->i32{0}")
            .unwrap_err()
            .contains("lib.dx:2:2")
    );
    fs::remove_dir_all(root).unwrap();
}
