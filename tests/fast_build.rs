use deox::{Sources, Timer};
use std::{fs, path::Path, process::Command};

fn ir(src: &str) -> String {
    Sources::load("test.dx", src)
        .unwrap()
        .llvm_ir(&mut Timer::new(false), false)
        .unwrap()
}

#[test]
fn simplify_only_proven_scalar_paths() {
    let code = ir(
        "fn unused()->i32{0} fn inc(x:i32)->i32{x+1} fn main()->i32{if 3<5{inc(41)}else{unused()}}",
    );
    assert!(code.contains("ret i32 42"));
    assert!(!code.contains("@inc") && !code.contains("@unused"));
    let dynamic =
        ir("extern fn getpid()->i32;fn double(x:i32)->i32{x+x}fn main()->i32{double(getpid())}");
    assert!(dynamic.contains("call i32 @getpid()") && dynamic.contains("call i32 @double"));
    assert!(!dynamic.contains("alloca"));
    let checked = ir("fn main()->i32{let x=usize(0);let y=x-1;42}");
    assert!(checked.contains("call {i64, i1} @llvm.usub.with.overflow.i64"));
    assert!(checked.contains("call void @llvm.trap()"));
    let recursive = ir("fn f()->i32{f()} fn main()->i32{f()}");
    assert!(recursive.contains("call i32 @f()"));
}

fn build(root: &Path, flags: &[&str], code: i32) -> String {
    let out = root.join("app");
    let result = Command::new(env!("CARGO_BIN_EXE_deox"))
        .arg("build")
        .arg(root.join("app.dx"))
        .args(["--timings", "--cache-dir"])
        .arg(root.join("cache"))
        .args(flags)
        .arg("-o")
        .arg(&out)
        .output()
        .unwrap();
    let log = String::from_utf8(result.stderr).unwrap();
    assert!(result.status.success(), "{log}");
    assert_eq!(
        Command::new(out).status().unwrap().code(),
        Some(code),
        "{log}"
    );
    log
}

#[test]
fn edited_unit_and_corrupt_executable() {
    let root = std::env::temp_dir().join(format!("deox-units-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    let mut src = String::from("extern fn getpid()->i32;\n");
    for i in 0..100 {
        src += &format!("fn fn_{i}(x:i32)->i32{{x+1}}\n")
    }
    src += "fn main()->i32{let p=getpid();let mut n=p;\n";
    for i in 0..100 {
        src += &format!("n=fn_{i}(n);\n")
    }
    src += "n-p-58}";
    let input = root.join("app.dx");
    fs::write(&input, &src).unwrap();
    let first = build(&root, &[], 42);
    let fast = first.contains("LLVM debug codegen");
    let second = build(&root, &[], 42);
    assert!(second.contains("source + object cache hit"), "{second}");
    if fast {
        assert!(
            first.contains("debug units: 0 reused, 3 compiled"),
            "{first}"
        );
        assert!(second.contains("executable cache hit"), "{second}");
        let exe = fs::read_dir(root.join("cache"))
            .unwrap()
            .map(|e| e.unwrap().path())
            .find(|p| p.extension().unwrap() == "dxe")
            .unwrap();
        fs::write(exe, b"bad data").unwrap();
        let repaired = build(&root, &[], 42);
        assert!(
            repaired.contains("object cache hit") && !repaired.contains("executable cache hit")
        );
    }
    fs::write(
        input,
        src.replace("fn_70(x:i32)->i32{x+1}", "fn_70(x:i32)->i32{x+2}"),
    )
    .unwrap();
    let edited = build(&root, &[], 43);
    if fast {
        assert!(
            edited.contains("debug units: 2 reused, 1 compiled"),
            "{edited}"
        );
        assert!(!edited.contains("executable cache hit"));
    }
    build(&root, &["--backend=llvm"], 43);
    build(&root, &["-O2"], 43);
    assert!(build(&root, &[], 43).contains("source + object cache hit"));
    fs::remove_dir_all(root).unwrap()
}

#[test]
fn function_cache_reuses_unmodified_callers() {
    let root = std::env::temp_dir().join(format!("deox-fn-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    let src = "extern fn getpid()->i32; fn change(x:i32)->i32{x+41} fn main()->i32{let x=getpid();change(x)-x}";
    let input = root.join("app.dx");
    fs::write(&input, src).unwrap();
    if build(&root, &[], 41).contains("LLVM debug codegen") {
        let flags = ["--function-cache"];
        let first = build(&root, &flags, 41);
        assert!(first.contains("0 reused, 2 compiled"), "{first}");
        fs::write(&input, src.replace("x+41", "x+42")).unwrap();
        let second = build(&root, &flags, 42);
        assert!(second.contains("1 reused, 1 compiled"), "{second}");
        assert!(build(&root, &flags, 42).contains("source + object cache hit"));
        fs::write(&input, include_str!("../examples/restart.dx")).unwrap();
        build(&root, &flags, 42);
    }
    fs::remove_dir_all(root).unwrap();
}
