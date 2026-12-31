use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
};

const DX: &str = env!("CARGO_BIN_EXE_deox");
struct Temp(PathBuf);
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
fn temp(label: &str) -> Temp {
    let p = std::env::temp_dir().join(format!("deox-san-{label}-{}", std::process::id()));
    fs::create_dir_all(&p).unwrap();
    Temp(p)
}
fn run(dir: &Path, source: &str, level: &str, mode: &str) -> Output {
    fs::write(dir.join("test.dx"), source).unwrap();
    let out = Command::new(DX)
        .current_dir(dir)
        .args([
            "build",
            "test.dx",
            "--test-trace",
            level,
            "--cache-dir",
            "cache",
            "-o",
            "app",
        ])
        .args((!mode.is_empty()).then(|| format!("--sanitize={mode}")))
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{mode} {level}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    Command::new(dir.join("app"))
        .current_dir(dir)
        .output()
        .unwrap()
}
const CONFLICT: &str = "fn main()->i32{let mut x=1;let a=&mut x;let b=&mut x;*a=42;*b}";
const FREE: &str = "import std::memory as mem; fn take(b:mem::Box<i32>)->(){} fn main()->i32{let b=mem::boxed(42);let r=(&b).get();take(b);*r}";

#[test]
fn invalidation_and_address_reuse() {
    let d = temp("errors");
    for (id, src) in [
        (
            "R0301",
            "fn escape()->&i32{let a=42;&a} fn main()->i32{let p=escape();*p}",
        ),
        (
            "R0301",
            "async fn calc(p:&i32)->i32{yield_now();*p} fn main()->i32{let mut t=if true{let n=42;calc(&n)}else{return 0;};poll(&mut t);poll(&mut t);result(&t)}",
        ),
        (
            "R0302",
            "struct R{x:i32} fn main()->i32{let a=R(1);let v=&a.x;let b=a;*v}",
        ),
        (
            "R0302",
            "enum E{A,B} fn main()->i32{let a=E::A();let v=&a;let b=a;if v is E::A {42}else{0}}",
        ),
        (
            "R0303",
            "import std::memory as mem; fn main()->i32{let mut v=mem::vec::<i32>();(&mut v).push(42);let r=(&v).get(usize(0));(&mut v).reserve(usize(100));*r}",
        ),
        (
            "R0304",
            "import std::memory as mem; fn main()->i32{let mut v=mem::vec::<i32>();(&mut v).push(42);let p=(&v).get(usize(0));(&mut v).pop();(&mut v).push(1);*p}",
        ),
        (
            "R0304",
            "import std::memory as mem; fn main()->i32{let mut t=mem::string(\"hi\");let b=(&t).as_bytes();(&mut t).clear();i32(b[0])}",
        ),
        (
            "R0304",
            "import std::memory as mem;fn main()->i32{let mut v=mem::vec::<i32>();v.push(42);let p=v.get(0);v.replace(0,1);*p}",
        ),
        ("R0306", FREE),
    ] {
        for opt in ["-O0", "-O2"] {
            let out = run(&d.0, src, opt, "lifetime");
            let err = String::from_utf8_lossy(&out.stderr);
            assert_eq!(out.status.code(), Some(86), "{src} {err}");
            assert!(
                err.contains(id)
                    && err.contains("borrowed at")
                    && err.contains("accessed at test.dx:"),
                "{err}"
            );
        }
    }
}
#[test]
fn borrow_checks_are_opt_in() {
    let d = temp("borrow");
    let ok = "struct Pair{a:i32,b:i32} fn main()->i32{let mut x=Pair(40,2);let a=&mut x.a;let b=&mut x.b;*a+*b}";
    let mut timer = deox_compiler::Timer::new(false);
    assert!(
        deox_compiler::check_source(CONFLICT, "test.dx", &mut timer, false)
            .unwrap()
            .is_empty()
    );
    assert!(
        deox_compiler::check_borrows(CONFLICT, "test.dx", &mut timer, false)
            .unwrap()
            .contains("W0304")
    );
    assert!(
        deox_compiler::check_borrows(ok, "test.dx", &mut timer, false)
            .unwrap()
            .is_empty()
    );
    for mode in ["", "borrow", "lifetime", ""] {
        let out = run(&d.0, CONFLICT, "-O0", mode);
        if mode == "borrow" {
            assert!(String::from_utf8_lossy(&out.stderr).contains("R0305"));
        } else {
            assert_eq!(out.status.code(), Some(42))
        }
    }
    assert_eq!(run(&d.0, ok, "-O2", "borrow").status.code(), Some(42));
}
#[test]
fn valid_programs_preserve_results() {
    let d = temp("valid");
    for src in [
        include_str!("../../../examples/async.dx"),
        include_str!("../../../tests/memory/task.dx"),
        include_str!("../../../tests/memory/drop.dx"),
        include_str!("../../../tests/memory/box.dx"),
        "import std::memory as mem;fn main()->i32{let mut v=mem::vec_in::<i32>(mem::limited_allocator(usize(8)));(&mut v).reserve(usize(2));(&mut v).push(42);let p=(&v).get(usize(0));(&mut v).reserve(usize(1));assert((&mut v).try_reserve(usize(100))==false);*p}",
    ] {
        let out = run(&d.0, src, "-O2", "borrow");
        assert_eq!(
            out.status.code(),
            Some(42),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
}
#[test]
fn compiler_rt_instruments_real_loads() {
    let d = temp("asan");
    let out = run(&d.0, FREE, "-O0", "address");
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(
        err.contains("AddressSanitizer: heap-use-after-free"),
        "{err}"
    );
    let out = run(
        &d.0,
        include_str!("../../../examples/owners.dx"),
        "-O2",
        "all",
    );
    assert_eq!(
        out.status.code(),
        Some(42),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

#[test]
fn ffi_receives_native_addresses_and_rejects_null() {
    let d = temp("ffi");
    fs::write(
        d.0.join("host.c"),
        r#"
#include <stddef.h>
int sum(int *data, size_t n) {return n == 2 ? data[0]+data[1] : 0;}
int *missing(void) {return NULL;}
"#,
    )
    .unwrap();
    assert!(
        Command::new("clang")
            .current_dir(&d.0)
            .args(["-c", "host.c"])
            .status()
            .unwrap()
            .success()
    );
    for (source, expected) in [
        (
            "extern fn sum(data:&[i32])->i32;fn main()->i32{let a=[20,22];sum(&a[0..2])}",
            42,
        ),
        (
            "extern fn missing()->&i32;fn main()->i32{let p=missing();*p}",
            86,
        ),
    ] {
        fs::write(d.0.join("test.dx"), source).unwrap();
        let build = Command::new(DX)
            .current_dir(&d.0)
            .args([
                "build",
                "test.dx",
                "--sanitize=undefined",
                "--link",
                "host.o",
            ])
            .output()
            .unwrap();
        assert!(
            build.status.success(),
            "{}",
            String::from_utf8_lossy(&build.stderr)
        );
        let out = Command::new(d.0.join("a.out")).output().unwrap();
        assert_eq!(out.status.code(), Some(expected));
        if expected == 86 {
            assert!(String::from_utf8_lossy(&out.stderr).contains("R0307"))
        }
    }
}
