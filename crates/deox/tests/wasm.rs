use deox_compiler::{Sources, Timer, target::Target};
use std::process::Command;

fn wasm(src: &str, name: &str) -> Sources {
    Sources::load("test.dx", src)
        .unwrap()
        .with_target(Target::parse(name).unwrap())
}

#[test]
fn usize_limits_follow_target_from_parsing_through_ctfe() {
    let timer = &mut Timer::new(false);
    for (value, error) in [
        ("4294967296usize", "E0003"),
        ("length::<4294967296>()", "E0003"),
        ("comptime { 0xffff_ffffusize + 1 }", "E0601"),
        ("comptime { 1usize << 32 }", "E0601"),
    ] {
        let src = format!(
            "fn length<comptime N:usize>() -> usize {{ N }} fn main() -> i32 {{ let x: usize = {value}; 42 }}"
        );
        Sources::load("test.dx", &src)
            .unwrap()
            .check(timer, false, false)
            .unwrap();
        let msg = wasm(&src, "wasm32-wasip1")
            .check(timer, false, false)
            .unwrap_err();
        assert!(msg.contains(error), "{msg}");
    }
}

#[test]
fn isize_checks_signed_target_limits() {
    let timer = &mut Timer::new(false);
    for value in [
        "2147483648isize",
        "-2147483649isize",
        "comptime { 1isize << 32 }",
    ] {
        let src = format!("fn main() -> i32 {{ let x: isize = {value}; 42 }}");
        Sources::load("test.dx", &src)
            .unwrap()
            .check(timer, false, false)
            .unwrap();
        let msg = wasm(&src, "wasm32-wasip1")
            .check(timer, false, false)
            .unwrap_err();
        assert!(msg.contains("E0003") || msg.contains("E0601"), "{msg}");
    }
}

#[test]
fn wasm_abi_distinguishes_usize_and_u64() {
    let ir = wasm(
        include_str!("../../../tests/wasm/bridge.dx"),
        "wasm32-unknown-unknown",
    )
    .llvm_ir(&mut Timer::new(false), false)
    .unwrap();
    for part in [
        "@llvm.uadd.with.overflow.i32",
        "@llvm.memmove.p0.p0.i32",
        "define i64 @wide(i64",
        "define i32 @offset(i32",
        "declare i64 @change(ptr, i32, ptr)",
        r#""wasm-import-module"="env""#,
        r#""wasm-export-name"="update""#,
    ] {
        assert!(ir.contains(part), "{part}");
    }
}

#[test]
fn bindings_reject_runtime_collisions_and_dangling_returns() {
    for (src, error) in [
        ("#[export] fn deox_alloc() -> i32 { 0 }", "reserved"),
        ("#[export] async fn local() {}", "native target"),
        (
            "extern fn run(f:impl Fn(i32)->i32)->i32; #[export] fn entry()->i32 {run([] |x:i32| {x})}",
            "callbacks require a native import",
        ),
        (
            "#[export] fn passthrough(x: &i32) -> &i32 { x }",
            "borrowed references",
        ),
    ] {
        for ts in [false, true] {
            let msg = wasm(src, "wasm32-freestanding")
                .web_bindings(&mut Timer::new(false), ts)
                .unwrap_err();
            assert!(msg.contains(error), "{msg}");
        }
    }
}

#[test]
fn incompatible_emit_and_target_are_diagnosed_before_linking() {
    for (emit, target, error) in [
        ("js", "wasm32-wasi", "freestanding"),
        ("wasm", "native", "wasm32 target"),
    ] {
        let result = Command::new(env!("CARGO_BIN_EXE_deox"))
            .args([
                "build",
                "../../examples/wasm/web.dx",
                "--emit",
                emit,
                "--target",
                target,
            ])
            .output()
            .unwrap();
        assert!(!result.status.success());
        assert!(String::from_utf8_lossy(&result.stderr).contains(error));
    }
}
