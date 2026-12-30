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
 import std.core; import std.stack as stacklib;
 fn main()->i32{
 let mut s=stacklib.stack()
 let z=core.unwrap_or((&mut s).pop(),0)
 (&mut s).push(40)
 (&mut s).push(2)
 z+core.unwrap_or((&mut s).pop(),0)+core.unwrap_or((&mut s).pop(),0)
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
    fs::write(root.join("lib.dx"), "pub trait Count{} pub struct X{}").unwrap();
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
    let body = "impl other.Count for other.X{} fn main()->i32{0}";
    assert!(build(&format!("import app.lib as other;{body}")).is_ok());
    assert!(
        build(&format!("import other;{body}"))
            .unwrap_err()
            .contains("orphan")
    );
    fs::write(
        root.join("vendor/lib.dx"),
        "pub trait Count{} pub struct X{} impl Count for X{}",
    )
    .unwrap();
    assert!(
        build(&format!("import other;{body}"))
            .unwrap_err()
            .contains("conflicting")
    );
    fs::write(root.join("lib.dx"), "import app.lib;").unwrap();
    assert!(
        build("import app.lib; fn main()->i32{0}")
            .unwrap_err()
            .contains("cycle")
    );
    fs::write(root.join("lib.dx"), "fn bad()->i32{\n missing\n}").unwrap();
    assert!(
        build("import app.lib; fn main()->i32{0}")
            .unwrap_err()
            .contains("lib.dx:2:2")
    );
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn visibility_and_abi_are_independent() {
    let root = std::env::temp_dir().join(format!("dx-visibility-{}", std::process::id()));
    fs::create_dir_all(root.join("src/pages")).unwrap();
    fs::write(root.join("deox.toml"), "").unwrap();
    fs::write(
        root.join("src/pages/home.dx"),
        r#"
        pub struct State { pub value:i32, hidden:i32 }
        impl State {
            pub fn get(&self)->i32 { self.hidden }
            fn secret(&self)->i32 { self.hidden }
        }
        pub fn state()->State {State(20,22)}
        fn private()->i32{1}
        pub fn value()->i32{private()}
        #[export] fn host_only()->i32{42}
        #[export] pub fn shared()->i32{42}
    "#,
    )
    .unwrap();
    fs::write(root.join("src/pages/other.dx"), "pub fn value()->i32{41}").unwrap();
    let path = root.join("src/main.dx");
    let build = |expr: &str| {
        compile(
            &format!(
                "import app.pages.home as h\nimport app.pages.other\nfn main()->i32{{let s=h.state();{expr}}}"
            ),
            path.to_str().unwrap(),
            false,
            &mut Timer::new(false),
        )
    };
    for expr in ["h.value()+other.value()", "s.value+s.get()", "h.shared()"] {
        let ir = build(expr).unwrap();
        assert!(ir.contains("@host_only(") && ir.contains("@shared("));
        assert!(!ir.contains("@value("));
    }
    for expr in [
        "h.private()",
        "h.host_only()",
        "s.hidden",
        "s.secret()",
        "h.State(1,2).value",
    ] {
        let err = build(expr).unwrap_err();
        assert!(err.contains("E0507"), "{expr}: {err}");
    }
    for expr in ["shared()", "value()", "h.unknown()"] {
        assert!(build(expr).is_err(), "{expr}");
    }
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn reject_legacy_syntax_and_conflicts() {
    for src in [
        "export fn f()->i32{42}",
        "mod core;",
        "dep core;",
        "use core::Option;",
        "import std.core as a;import std.stack as a;",
        "import std.core;fn core(){}",
        "import std.core.*;",
    ] {
        assert!(
            compile(
                &format!("{src}fn main()->i32{{42}}"),
                "test.dx",
                false,
                &mut Timer::new(false)
            )
            .is_err(),
            "{src}"
        );
    }
}

#[test]
fn nested_package_uses_its_own_root_and_file_scope() {
    let root = std::env::temp_dir().join(format!("dx-roots-{}", std::process::id()));
    let vendor = root.join("vendor/src");
    fs::create_dir_all(&vendor).unwrap();
    fs::write(root.join("deox.toml"), "[dependencies]\nui={path='vendor'}").unwrap();
    fs::write(root.join("vendor/deox.toml"), "").unwrap();
    fs::write(
        vendor.join("layout.dx"),
        "pub fn Buffer(comptime T:type,comptime N:usize)->type{[T;N]} pub fn size()->i32{42}",
    )
    .unwrap();
    fs::write(vendor.join("panel.dx"),"import app.layout; pub fn value()->i32{let b:layout.Buffer(i32,2)=[0,1];layout.size()+b[0]}").unwrap();
    let path = root.join("main.dx");
    let build = |expr: &str| {
        compile(
            &format!("import ui.panel; fn main()->i32{{{expr}}}"),
            path.to_str().unwrap(),
            false,
            &mut Timer::new(false),
        )
    };
    build("panel.value()").unwrap();
    assert!(build("layout.size()").is_err());
    assert!(build("size()").is_err());
    assert!(
        compile(
            "import app.vendor.src.panel;fn main()->i32{panel.value()}",
            path.to_str().unwrap(),
            false,
            &mut Timer::new(false)
        )
        .unwrap_err()
        .contains("E0508")
    );
    fs::write(
        vendor.join("layout.dx"),
        "import app.panel; pub fn size()->i32{panel.value()}",
    )
    .unwrap();
    let msg = build("panel.value()").unwrap_err();
    assert!(
        msg.contains("E0505") && msg.contains("panel.dx ->") && msg.contains("layout.dx ->"),
        "{msg}"
    );
    fs::remove_dir_all(root).unwrap();
}
