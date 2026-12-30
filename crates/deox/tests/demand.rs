use deox_compiler::{Sources, Timer};
use std::{fs, process::Command};

fn ir(src: &str, debug: bool) -> Result<String, String> {
    Sources::configured("test.dx", src, debug, false)?.llvm_ir(&mut Timer::new(false), false)
}

#[test]
fn release_limits_inlining_only_at_large_single_use_subtrees() {
    let mut source = String::from(
        "extern fn getpid()->i32;
         fn shared(n:i32)->i32 {if n<0 {return shared(n+1);} n}
         fn main()->i32 {let mut n=getpid();",
    );
    for i in 0..6 {
        source += &format!("n=group_{i}(n);");
    }
    source += "n}";
    for i in 0..6 {
        source += &format!("fn group_{i}(x:i32)->i32{{let mut n=shared(x);");
        for j in 0..90 {
            source += &format!("n=leaf_{i}_{j}(n);");
        }
        source += "n}";
        for j in 0..90 {
            source += &format!(
                "fn leaf_{i}_{j}(n:i32)->i32{{let x=(n*3+{j})%65521;if x<97{{return x+1;}} x}}"
            );
        }
    }
    assert!(!ir(&source, true).unwrap().contains("noinline"));
    let code = ir(&source, false).unwrap();
    let kept = code
        .lines()
        .filter(|line| line.contains("noinline"))
        .collect::<Vec<_>>();
    assert!(!kept.is_empty());
    assert!(kept.iter().all(|line| line.contains("@group_")), "{kept:?}");
}

#[test]
fn inactive_files_are_never_opened_and_branches_are_expressions() {
    let src = r#"
    comptime if build::debug {import app::absent;}
    comptime if build::release {fn value()->i32{42}} else {fn value()->i32{missing()}}
    fn main()->i32 {
        comptime if build::debug {absent::missing()}
        let x=comptime if build::release {value()} else {unknown()};
        x
    }"#;
    assert!(ir(src, true).unwrap_err().contains("absent.dx"));
    let code = ir(src, false).unwrap();
    assert!(code.contains("ret i32 42"));
    assert!(!code.contains("br i1"));
    assert!(ir("fn main()->i32 { comptime if build::debug {comptime if build::release {bad()} else {42}} else {bad()} }",true).is_ok());
}

#[test]
fn missing_semicolon_points_past_both_profile_branches() {
    let stmt = "    let n = comptime if build::debug { 42 } else { 0 }";
    let src = format!("fn main()->i32 {{\n{stmt}\n    n\n}}");
    let expected = format!("test.dx:2:{}: E0002 expected ';'", stmt.len() + 1);
    for debug in [false, true] {
        let error = ir(&src, debug).unwrap_err();
        assert!(error.contains(&expected), "{error}");
    }
}

#[test]
fn named_imports_trigger_loading_and_validate_names() {
    let src = "import app::never_read as other;fn main()->i32{42}";
    assert!(ir(src, true).is_ok());
    assert!(
        Sources::configured("test.dx", src, true, true)
            .err()
            .unwrap()
            .contains("never_read.dx")
    );
    assert!(
        ir(&src.replace("{42}", "{other::unused()}"), true)
            .unwrap_err()
            .contains("never_read.dx")
    );
    assert!(
        ir(
            "import std::core;fn main()->i32{core::unwrap_or(core::Option::Some(42),0)}",
            true
        )
        .is_ok()
    );
    assert!(
        ir("import std::core;fn main()->i32{core::unknown()}", true)
            .unwrap_err()
            .contains("E0506")
    );
    assert!(
        ir("use missing::unused;fn main()->i32{42}", true)
            .unwrap_err()
            .contains("E0506")
    );
}

#[test]
fn declarations_are_checked_and_dead_bodies_do_not_lower() {
    for body in ["missing()", "???", "false"] {
        let src = format!("fn dead()->i32{{{body}}} fn main()->i32{{42}}");
        assert!(ir(&src, true).is_ok());
        assert!(
            Sources::configured("test.dx", &src, true, true)
                .unwrap()
                .check(&mut Timer::new(false), false, false)
                .is_err()
        );
        assert!(ir(&src.replace("{42}", "{dead()}"), true).is_err());
    }
    assert!(
        ir("fn dead(){} fn dead(){} fn main()->i32{42}", true)
            .unwrap_err()
            .contains("duplicate")
    );
    let code = ir(
        r#"import std::memory as mem;
        struct Unused{n:i32}
        extern fn log(data:&[u8]);
        impl Drop for Unused {fn drop(self){log("secret")}}
        async fn background()->i32{missing()}
        fn cycle()->i32{other()}
        fn other()->i32{cycle()+missing()}
        fn main()->i32{42}"#,
        true,
    )
    .unwrap();
    for dead in [
        "@log",
        "@text",
        "@malloc",
        "@destroy",
        "@dx.",
        "@background",
        "%S0",
    ] {
        assert!(!code.contains(dead), "{dead}: {code}");
    }
}

#[test]
fn profile_is_part_of_the_source_cache_key() {
    let src = "fn main()->i32{comptime if build::debug {41} else {42}}";
    let dir = std::env::temp_dir().join(format!("dx-profile-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let input = dir.join("state.dx");
    fs::write(&input, src).unwrap();
    let exe = dir.join("app");
    for (profile, code) in [("debug", 41), ("release", 42), ("debug", 41)] {
        assert!(
            Command::new(env!("CARGO_BIN_EXE_deox"))
                .arg("build")
                .arg(&input)
                .args(["-O2", "--profile", profile, "--cache-dir"])
                .arg(&dir)
                .arg("-o")
                .arg(&exe)
                .status()
                .unwrap()
                .success()
        );
        assert_eq!(Command::new(&exe).status().unwrap().code(), Some(code));
    }
    fs::write(&input, "fn dead(){bad()}fn main()->i32{42}").unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_deox"))
        .args(["check", "--all"])
        .arg(&input)
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("bad"));
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn snapshots_survive_restarts_and_field_changes() {
    let dir = std::env::temp_dir().join(format!("dx-restart-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    fs::write(
        dir.join("io.c"),
        r#"#include <stdio.h>
#include <stddef.h>
void save_bytes(const unsigned char *p,size_t n){fwrite(p,1,n,stdout);}
size_t load_bytes(unsigned char *p,size_t n){return fread(p,1,n,stdin);}"#,
    )
    .unwrap();
    assert!(
        Command::new("clang")
            .current_dir(&dir)
            .args(["-c", "io.c"])
            .status()
            .unwrap()
            .success()
    );
    let build = |src: &str| {
        fs::write(dir.join("app.dx"), src).unwrap();
        assert!(
            Command::new(env!("CARGO_BIN_EXE_deox"))
                .current_dir(&dir)
                .args(["build", "app.dx", "--link", "io.o", "-o", "app"])
                .status()
                .unwrap()
                .success()
        );
    };
    build(
        r#"import std::memory as mem;
    extern fn save_bytes(data:&[u8]);
    #[persist] struct State { count:i32, query:mem::String, active:bool, old:u8, index:usize, large:u64 }
    fn main()->i32 {
        let state=State(-42,mem::string("世界"),true,8u8,17,0xffff_ffff_ffff_ffffu64);
        let bytes=state.save();
        save_bytes(bytes.as_slice());
        0
    }"#,
    );
    let run = || Command::new(dir.join("app"));
    let saved = run().output().unwrap();
    assert!(saved.status.success());
    assert!(saved.stdout.starts_with(b"DX\x01"));
    fs::write(dir.join("snapshot"), &saved.stdout).unwrap();
    build(
        r#"import std::memory as mem;
    extern fn load_bytes(data:&mut [u8])->usize;
    #[persist] struct State { large:u64, active:i32, #[rename("count")] total:i32, query:mem::String,
        index:usize, added:u8, #[transient] texture:u64 }
    fn main()->i32 {
        let mut data=mem::Vec::<u8>::new();
        for i in 0..512 {data.push(0u8)}
        let n=load_bytes(data.as_mut_slice());
        let v=data.as_slice();
        let mut state=State(0u64,7,0,mem::string(""),0,5u8,9u64);
        assert(!state.restore(&v[0..n-1]));
        assert(state.total==0);
        assert(state.restore(&v[0..n]));
        assert(state.large==0xffff_ffff_ffff_ffffu64 && state.active==7 && state.index==17);
        assert(state.added==5u8 && state.texture==9u64 && (&state.query).as_bytes().len()==6);
        0-state.total
    }"#,
    );
    assert_eq!(
        run()
            .stdin(fs::File::open(dir.join("snapshot")).unwrap())
            .status()
            .unwrap()
            .code(),
        Some(42)
    );
    fs::remove_dir_all(dir).unwrap();
    let code=ir("#[persist] struct State{x:i32} fn main()->i32{let state=State(42); comptime if build::debug {state.save();};state.x}",false).unwrap();
    for name in ["@dx_", "@text.", "@malloc", "save", "restore"] {
        assert!(!code.contains(name), "{code}");
    }
}

#[test]
fn invalid_string_does_not_partially_restore_other_fields() {
    let root = std::env::temp_dir().join(format!("dx-bad-string-{}", std::process::id()));
    fs::create_dir_all(&root).unwrap();
    fs::write(
        root.join("app.dx"),
        r#"
        import std::memory as mem;
        #[persist] struct State { count:i32, name:mem::String }
        fn main()->i32 {
            let old=State(1,mem::string("abc"));
            let mut bytes=old.save();
            let last=bytes.len()-1;
            bytes[last]=255u8;
            let mut current=State(42,mem::string("kept"));
            assert(!current.restore(bytes.as_slice()));
            assert((&current.name).as_bytes().len()==4);
            current.count
        }
    "#,
    )
    .unwrap();
    assert!(
        Command::new(env!("CARGO_BIN_EXE_deox"))
            .current_dir(&root)
            .args(["build", "app.dx", "--profile", "debug", "-O2", "-o", "app"])
            .status()
            .unwrap()
            .success()
    );
    assert_eq!(
        Command::new(root.join("app")).status().unwrap().code(),
        Some(42)
    );
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn debug_rust_bindings_share_the_snapshot_keys() {
    let src = r#"
        #[persist] struct State {
            #[rename("prior")] count:i32, #[transient] disabled:bool, scale:f32
        }
        #[persist] struct Settings { active:bool }
        #[export] fn run()->i32 {42}
    "#;
    let bindings = |debug| {
        Sources::configured("fixture.dx", src, debug, false)
            .unwrap()
            .rust_bindings(&mut Timer::new(false), false)
            .unwrap()
    };
    let debug = bindings(true);
    assert!(debug.contains(r#"r#State: &[&str] = &["State.prior:i32", "State.scale:f32"]"#));
    assert!(debug.contains(r#"r#Settings: &[&str] = &["Settings.active:bool"]"#));
    assert!(!debug.contains("disabled") && !debug.contains("State.count"));
    let release = bindings(false);
    assert!(!release.contains("__deox_persist") && !release.contains("State.prior"));
}
