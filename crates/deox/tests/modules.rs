use deox_compiler::{Timer, compile};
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
    run("tokens", include_str!("../../../examples/tokens.dx"), "");
    run(
        "stack",
        r#"
 import std::core; import std::stack as stacklib;
 fn main()->i32{
 let mut s=stacklib::stack();
 let z=core::unwrap_or((&mut s).pop(),0);
 (&mut s).push(40);
 (&mut s).push(2);
 z+core::unwrap_or((&mut s).pop(),0)+core::unwrap_or((&mut s).pop(),0)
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
 match i {Item::Good(ref r)=>r.n, Item::Bad(_)=>0, Item::Empty=>0}
 }
 fn main()->i32{read(Item::Empty())+read(Item::Bad(R(7)))+read(Item::Good(R(42)))}
 "#,
        "7\n42\n",
    )
}
#[test]
fn owned_match_transfers_one_payload_and_drops_the_rest() {
    run(
        "owned-match",
        r#"struct R { n:i32 }
        impl Drop for R {fn drop(self){trace(self.n);}}
        enum E {A(R), B(R)}
        fn read(e:E)->i32 {
            match e {E::A(r)=>{trace(1);r.n},E::B(_)=>0}
        }
        fn main()->i32 {read(E::B(R(7)))+read(E::A(R(42)))}"#,
        "7\n1\n42\n",
    )
}
#[test]
fn diagnostics() {
    for (s, code) in [
        ("enum E{A,B} fn main()->i32{match E::A(){E::A=>0}}", "E0502"),
        (
            "enum E{A} fn main()->i32{match E::A(){E::A=>0,E::A=>1}}",
            "E0501",
        ),
        (
            "struct R{} enum E{A(R)} fn main()->i32{let e=E::A(R());match &e{E::A(x)=>0}}",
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
    fs::write(
        root.join("actions.dx"),
        "pub trait Read{} pub struct Write{pub n:i32} pub enum Action{Read,Write(Write)}
         pub fn is(a:&Action)->bool{a is (Action::Read | Action::Write(_))}",
    )
    .unwrap();
    build(
        r#"import app::actions;
        fn main()->i32 {
            let act=actions::Action::Write(actions::Write(42));
            let is=actions::is(&act);
            assert(is && act is (actions::Action::Read | actions::Action::Write(_)));
            match act {actions::Action::Read=>0,actions::Action::Write(ref payload)=>payload.n}
        }"#,
    )
    .unwrap();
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
    let body = "impl other::Count for other::X{} fn main()->i32{0}";
    assert!(build(&format!("import app::lib as other;{body}")).is_ok());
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
    fs::write(root.join("lib.dx"), "import app::lib;").unwrap();
    assert!(
        build("import app::lib; fn main()->i32{0}")
            .unwrap_err()
            .contains("cycle")
    );
    fs::write(root.join("lib.dx"), "fn bad()->i32{\n missing\n}").unwrap();
    assert!(
        build("import app::lib; fn main()->i32{0}")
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
                "import app::pages::home as h;\nimport app::pages::other;\nfn main()->i32{{let s=h::state();{expr}}}"
            ),
            path.to_str().unwrap(),
            false,
            &mut Timer::new(false),
        )
    };
    for expr in [
        "h::value()+other::value()",
        "s.value+s.get()",
        "h::shared()",
    ] {
        let ir = build(expr).unwrap();
        assert!(ir.contains("@host_only(") && ir.contains("@shared("));
        assert!(!ir.contains("@value("));
    }
    for expr in [
        "h::private()",
        "h::host_only()",
        "s.hidden",
        "s.secret()",
        "h::State(1,2).value",
    ] {
        let err = build(expr).unwrap_err();
        assert!(err.contains("E0507"), "{expr}: {err}");
    }
    for expr in ["shared()", "value()", "h::unknown()"] {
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
        "import std::core as a;import std::stack as a;",
        "import std::core;fn core(){}",
        "import std::core::*;",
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
    fs::write(vendor.join("panel.dx"),"import app::layout; pub fn value()->i32{let b:layout::Buffer(i32,2)=[0,1];layout::size()+b[0]}").unwrap();
    let path = root.join("main.dx");
    let build = |expr: &str| {
        compile(
            &format!("import ui::panel; fn main()->i32{{{expr}}}"),
            path.to_str().unwrap(),
            false,
            &mut Timer::new(false),
        )
    };
    build("panel::value()").unwrap();
    assert!(build("layout::size()").is_err());
    assert!(build("size()").is_err());
    assert!(
        compile(
            "import app::vendor::src::panel;fn main()->i32{panel::value()}",
            path.to_str().unwrap(),
            false,
            &mut Timer::new(false)
        )
        .unwrap_err()
        .contains("E0508")
    );
    fs::write(
        vendor.join("layout.dx"),
        "import app::panel; pub fn size()->i32{panel::value()}",
    )
    .unwrap();
    let msg = build("panel::value()").unwrap_err();
    assert!(
        msg.contains("E0505") && msg.contains("panel.dx ->") && msg.contains("layout.dx ->"),
        "{msg}"
    );
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn disk_std_is_a_complete_live_snapshot_for_build_check_and_test() {
    let root = std::env::temp_dir().join(format!("dx-std-{}", std::process::id()));
    let lib = root.join("lib");
    fs::create_dir_all(&lib).unwrap();
    let command = |args: &[&str], error: Option<&str>| {
        let r = Command::new(env!("CARGO_BIN_EXE_deox"))
            .current_dir(&root)
            .args(args)
            .output()
            .unwrap();
        let log = String::from_utf8_lossy(&r.stderr).into_owned();
        if let Some(code) = error {
            assert!(!r.status.success() && log.contains(code), "{args:?}: {log}");
        } else {
            assert!(r.status.success(), "{args:?}: {log}");
        }
        log
    };
    fs::write(
        root.join("main.dx"),
        "import std::widget; fn main()->i32{widget::count()}",
    )
    .unwrap();
    fs::write(
        lib.join("widget.dx"),
        "import std::model; pub fn count()->i32{model::value()+1}",
    )
    .unwrap();
    let build = [
        "build",
        "main.dx",
        "--std-dir",
        "lib",
        "--cache-dir",
        "cache",
        "--timings",
        "-o",
        "app",
    ];
    let model = lib.join("model.dx");
    command(&["check", "main.dx"], Some("E0505"));
    for n in [40, 41] {
        fs::write(&model, format!("pub fn value()->i32{{{n}}}")).unwrap();
        command(&["check", "--std-dir", "lib", "main.dx", "--all"], None);
        assert!(!command(&build, None).contains("source + object cache hit"));
        let code = Command::new(root.join("app")).status().unwrap().code();
        assert_eq!(code, Some(n + 1));
        assert!(command(&build, None).contains("source + object cache hit"));
    }
    fs::write(
        root.join("tests.dx"),
        "import std::widget; #[test] fn live(){assert(widget::count()==42)}",
    )
    .unwrap();
    command(&["test", "tests.dx", "--std-dir=lib"], None);
    fs::write(&model, "pub fn value()->i32{missing()}").unwrap();
    assert!(command(&build, Some("E0102")).contains("model.dx"));
    fs::write(
        &model,
        "import std::core; pub fn value()->i32{core::unwrap_or(core::Option::Some(42),0)}",
    )
    .unwrap();
    // No fallback to a copy of std::core embedded in the binary.
    assert!(command(&build, Some("E0505")).contains("core.dx"));
    fs::write(
        &model,
        "import app::extra; pub fn value()->i32{extra::foo()}",
    )
    .unwrap();
    command(&build, Some("E0508"));
    fs::write(
        &model,
        "import std::widget; pub fn value()->i32{widget::count()}",
    )
    .unwrap();
    command(&build, Some("E0505"));
    fs::remove_file(&model).unwrap();
    std::os::unix::fs::symlink("../main.dx", &model).unwrap();
    command(&build, Some("E0508"));
    assert_eq!(
        Command::new(root.join("app")).status().unwrap().code(),
        Some(42)
    );
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn bundled_and_disk_std_emit_identical_ir() {
    let ir = |args: &[&str]| {
        let r = Command::new(env!("CARGO_BIN_EXE_deox"))
            .args(["build", "../../examples/gui.dx", "--emit=llvm-ir"])
            .args(args)
            .output()
            .unwrap();
        assert!(r.status.success(), "{}", String::from_utf8_lossy(&r.stderr));
        r.stdout
    };
    assert!(ir(&[]) == ir(&["--std-dir", "../../lib"]));
}

#[test]
fn paths_and_value_members_are_distinct() {
    run(
        "paths",
        r#"
        import std::memory as mem;
        import std::core;
        struct Local { value:i32 }
        enum Size { Small, Large }
        impl Size { fn initial()->Size { Size::Small() } }
        fn main()->i32 {
            let mem=Local(40);
            let mut values=mem::Vec::<i32>::new();
            values.push(mem.value);
            let item=core::Option::<i32>::Some(2);
            let core::Option::Some(delta)=item else {return 0;};
            match Size::initial() {
                Size::Small=>values[0]+delta,
                Size::Large=>0
            }
        }
    "#,
        "",
    );
    // A value access alone must never activate an import.
    let src = "import app::unread as a;struct X{x:i32} fn main()->i32{let a=X(42);a.x}";
    let inputs = deox_compiler::Sources::configured("main.dx", src, true, false).unwrap();
    inputs.check(&mut Timer::new(false), false, false).unwrap();
}

#[test]
fn reject_ambiguous_or_old_path_spellings() {
    for (body, diagnostic) in [
        ("import std.core; fn main()->i32{42}", "E0506"),
        (
            "import std::memory as mem;fn main()->i32{mem.allocator();42}",
            "E0506",
        ),
        (
            "struct X{} impl X{fn new()->X{X()}} fn main()->i32{X.new();42}",
            "E0506",
        ),
        (
            "import std::memory as m;fn main()->i32{m::Vec::<i32>.new();42}",
            "E0506",
        ),
        (
            "import std::core;fn main()->i32{core::Option::None::<i32>();42}",
            "E0401",
        ),
        ("enum E{A} fn main()->i32{let x:E=.A;42}", "E0501"),
        ("enum E{A} fn main()->i32{match E::A(){A=>42}}", "E0501"),
        (
            "enum E{A} impl E{fn A()->i32{0}} fn main()->i32{42}",
            "E0107",
        ),
    ] {
        let err = compile(body, "test.dx", false, &mut Timer::new(false)).unwrap_err();
        assert!(err.contains(diagnostic), "{body}: {err}");
    }
}
