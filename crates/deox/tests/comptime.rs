use deox_compiler::{Timer, compile};
use std::{fs, process::Command};
const CT: &str = include_str!("../../../examples/comptime.dx");
fn ir(src: &str) -> Result<String, String> {
    compile(src, "ct.dx", false, &mut Timer::new(false))
}
#[test]
fn folding_and_specialization() {
    let output = ir(CT).unwrap();
    assert!(!output.contains("call i32 @sum"));
    let path = std::env::temp_dir().join(format!("deox-ct-{}", std::process::id()));
    for opt in ["-O0", "-O2"] {
        let cmd = Command::new(env!("CARGO_BIN_EXE_deox"))
            .args([
                "build",
                "../../examples/comptime.dx",
                "--timings",
                opt,
                "-o",
            ])
            .arg(&path)
            .output()
            .unwrap();
        let log = String::from_utf8_lossy(&cmd.stderr);
        assert!(cmd.status.success(), "{log}");
        for line in [
            "generic bodies checked: 1",
            "instances: 2",
            "comptime cache hits: 1",
        ] {
            assert!(log.lines().any(|s| s == line), "{log}")
        }
        assert_eq!(Command::new(&path).status().unwrap().code(), Some(42))
    }
    fs::remove_file(path).unwrap();
}
#[test]
fn bounded_and_pure() {
    for (src, code) in [
        ("#[false] fn main()->i32{0}", "E0601"),
        ("#[42] fn main()->i32{0}", "E0601"),
        ("fn main()->i32{let x=1;comptime(x)}", "E0601"),
        (
            "extern fn abs(x:i32)->i32;fn main()->i32{comptime(abs(2))}",
            "E0601",
        ),
        (
            "comptime fn f()->i32{f()}fn main()->i32{comptime(f())}",
            "E0603",
        ),
        (
            "comptime fn f(x:i32)->i32{f(x+1)} fn main()->i32{comptime(f(0))}",
            "E0603",
        ),
        (
            "comptime fn f()->i32{while true{};0}fn main()->i32{comptime(f())}",
            "E0603",
        ),
        (
            "struct B<T>{x:T} struct A{b:B<A>}fn main()->i32{size_of::<A>()}",
            "E0602",
        ),
        ("struct A{x:[u64;4294967295]}fn main()->i32{0}", "E0602"),
        (
            "#[size_of::<T>()==4] fn f<T>()->i32{1}fn main()->i32{f::<bool>()}",
            "E0601",
        ),
    ] {
        let err = ir(src).unwrap_err();
        assert!(err.contains(code), "{err}")
    }
}
#[test]
fn selected_branch_only_and_layout() {
    let s = "struct P{a:u8,b:usize} comptime fn recurse()->i32{recurse()} #[size_of::<P>()==16] fn main()->i32{comptime if true{42}else{comptime(recurse())}}";
    let result = ir(s).unwrap();
    assert!(result.contains("store i32 42"));
}

#[test]
fn specialize_before_expanding_dead_calls() {
    let s = r#"
 struct Wrap<T>{value:T}
 fn adjust<T>(x:T)->T{
     comptime if same_type::<T,i32>() {x+x} else {x}
 }
 fn recurse<T>(x:T)->i32{
     comptime if same_type::<T,Wrap<i32>>() {42} else {recurse(Wrap(x))}
 }
 fn main()->i32{
     assert(adjust(true));
     assert(adjust(21)==42);
     recurse(1)
 }
 "#;
    let result = ir(s).unwrap();
    assert_eq!(result.matches("define internal i32 @recurse.").count(), 2);
    assert!(result.contains("add i32"));
    assert!(ir(&s.replace("comptime if", "if")).is_err());
}

#[test]
fn mixed_specializations_have_only_runtime_parameters() {
    let src = include_str!("../../../examples/specialize.dx");
    let output = ir(src).unwrap();
    assert_eq!(output.matches("define internal i32 @adjust.").count(), 1);
    assert!(
        output
            .lines()
            .any(|l| l.contains("define internal i32 @adjust.") && l.ends_with("(i32 %a0) {"))
    );
    assert!(!output.contains("call i32 @twice"));
    assert!(!output.contains("@UInt"));
    let path = std::env::temp_dir().join(format!("deox-specialize-{}", std::process::id()));
    for opt in ["-O0", "-O2"] {
        let result = Command::new(env!("CARGO_BIN_EXE_deox"))
            .args(["build", "../../examples/specialize.dx", opt, "-o"])
            .arg(&path)
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        assert_eq!(Command::new(&path).status().unwrap().code(), Some(42));
    }
    fs::remove_file(path).unwrap();
}

#[test]
fn values_types_and_forwarding_form_one_key() {
    let output = ir(r#"
    fn choose<T,comptime flag:bool>(x:i32)->i32{
        comptime if flag {x+size_of::<T>()}else{x}
    }
    fn forward<T,comptime flag:bool>(x:i32)->i32{choose::<T,flag>(x)}
    fn main()->i32{
        choose::<i32,true>(0);
        forward::<i32,true>(1);
        choose::<i32,false>(2);
        choose::<bool,true>(3)
    }
    "#)
    .unwrap();
    assert_eq!(output.matches("define internal i32 @choose.").count(), 3);
}

#[test]
fn inferred_lengths_and_type_functions() {
    let output = ir(r#"
    fn Buffer(comptime T:type,comptime N:usize)->type{[T;N]}
    struct Fixed<T, comptime N:usize>{data:Buffer(T,N)}
    fn count<T,comptime N:usize>(a:Fixed<T,N>)->i32{i32(N)}
    fn main()->i32{
        count(Fixed([1,2]));
        count(Fixed::<i32,2>([2,3]));
        count(Fixed([1,2,3]))
    }
    "#)
    .unwrap();
    assert_eq!(output.matches("define internal i32 @count.").count(), 2);
    assert!(output.contains("[2 x i32]"));
    assert!(output.contains("[3 x i32]"));
}

#[test]
fn prune_before_request_and_bound_expansion() {
    let src = "fn step(comptime n:i32,x:i32)->i32{comptime if n==0{x}else{step(n-1,x+1)}} fn main()->i32{step(2,40)}";
    let output = ir(src).unwrap();
    assert_eq!(output.matches("define internal i32 @step.").count(), 3);
    assert!(!output.contains("br i1"));
    assert!(
        ir(&src.replace("n-1", "n+1"))
            .unwrap_err()
            .contains("E0404")
    );
}

#[test]
fn blocks_and_reflection() {
    let output = ir(r#"
    #[immovable] struct Token{value:i32}
    struct Pair<T>{first:T,second:u8}
    fn main()->i32{
        comptime {
            assert(is_movable::<Token>()==false);
            assert(is_copy::<i32>());
            assert(field_count::<Pair<i32>>()==2);
            assert(align_of::<Pair<i32>>()==4);
            let mut total=36;
            comptime for field in fields(Pair<i32>){
                total=total+field.size+field.index;
            }
            total
        }
    }
    "#)
    .unwrap();
    assert!(output.contains("store i32 42"));
}

#[test]
fn invalid_comptime_inputs_are_diagnostics() {
    for (src, code) in [
        (
            "fn f(comptime n:i32)->i32{n} fn main()->i32{let v=1;f(v)}",
            "E0601",
        ),
        ("fn f<T>()->i32{0}fn main()->i32{f::<3>()}", "E0604"),
        (
            "fn f<comptime n:bool>()->i32{0}fn main()->i32{f::<i32>()}",
            "E0604",
        ),
        (
            "fn f<comptime n:usize>()->i32{i32(n)}fn main()->i32{f::<true>()}",
            "E0604",
        ),
        (
            "struct A<comptime n:usize>{a:[i32;n]}fn main()->i32{A::<2>([1]);0}",
            "E0103",
        ),
        ("fn main()->i32{comptime {assert(false);42}}", "E0601"),
        ("fn main()->i32{let mut x=0;comptime {x=42;};x}", "E0601"),
        ("fn main()->i32{comptime(i32(usize(0)-1))}", "E0601"),
        ("fn main()->i32{comptime for f in fields(i32){};0}", "E0604"),
        ("fn main()->i32{size_of::<3>()}", "E0604"),
        (
            "fn f(comptime n:i32)->i32{n}fn main()->i32{f(false)}",
            "E0604",
        ),
    ] {
        let error = ir(src).unwrap_err();
        assert!(error.contains(code), "{src}\n{error}");
    }
}

#[test]
fn type_parameters_and_blocks_leave_no_runtime_slots() {
    let output = ir(r#"
        #[comptime {let limit=3;n<=limit}]
        fn inc(comptime T:type,comptime n:i32,x:T)->i32{
            comptime {let k=size_of::<T>();k+n}
        }
        fn main()->i32{inc(1,2)+inc::<i32>(1,3)}
    "#)
    .unwrap();
    assert_eq!(output.matches("define internal i32 @inc.").count(), 1);
    let body = output
        .split("define internal i32 @inc.")
        .nth(1)
        .unwrap()
        .split('}')
        .next()
        .unwrap();
    assert_eq!(body.matches("alloca").count(), 2);
    assert!(body.contains("store i32 5"));
}

#[test]
fn scalar_limits_and_invalid_operations() {
    for (expr, error) in [
        ("comptime(i64(9223372036854775808.0))", "E0601"),
        ("comptime(i64(0.0 / 0.0))", "E0601"),
        ("comptime(u32(-1))", "E0601"),
        ("comptime(u32(1.0 / 0.0))", "E0601"),
        ("comptime(i64(0xffff_ffff_ffff_ffffu64))", "E0601"),
        ("comptime(-9223372036854775808i64 / -1)", "E0601"),
        ("comptime(10u32 >> 32)", "E0601"),
        ("1.0f32 & 1.0f32", "E0109"),
        ("1.0 << 1", "E0109"),
        ("~1.0", "E0109"),
        ("5e+", "E0003"),
        ("1e39f32", "E0003"),
        ("4294967296u32", "E0003"),
        ("9223372036854775808i64", "E0003"),
    ] {
        let src = format!("fn main()->i32{{let x={expr};42}}");
        let msg = ir(&src).unwrap_err();
        assert!(msg.contains(error), "{expr}: {msg}");
    }
}

#[test]
fn math_rejects_mismatched_widths_and_invalid_intervals() {
    for (expr, code) in [
        ("math::min(1.0f32, 2.0f64)", "E0103"),
        ("math::lerp(1, 2, 3)", "E0402"),
        ("math::from_bits(0u8)", "E0109"),
        ("math::clamp(4, 0)", "E0103"),
        ("math::floor(42)", "E0109"),
        ("comptime(math::clamp(0.0, 2, 1))", "E0601"),
        ("comptime(math::clamp(0.0, 0, 0.0/0.0))", "E0601"),
    ] {
        let msg = ir(&format!(
            "import std::math; fn main()->i32{{let n={expr};42}}"
        ))
        .unwrap_err();
        assert!(msg.contains(code), "{expr}: {msg}");
    }
}
