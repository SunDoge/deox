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
        ("fn main()->i32{let x=1;comptime { x }}", "E0601"),
        (
            "extern fn abs(x:i32)->i32;fn main()->i32{comptime { abs(2) }}",
            "E0601",
        ),
        (
            "comptime fn f()->i32{f()}fn main()->i32{comptime { f() }}",
            "E0603",
        ),
        (
            "comptime fn f(x:i32)->i32{f(x+1)} fn main()->i32{comptime { f(0) }}",
            "E0603",
        ),
        (
            "comptime fn f()->i32{while true{};0}fn main()->i32{comptime { f() }}",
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
    let s = "struct P{a:u8,b:usize} comptime fn recurse()->i32{recurse()} #[size_of::<P>()==16] fn main()->i32{comptime if true{42}else{comptime { recurse() }}}";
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
fn block_arguments_share_inferred_instances_and_check_lengths() {
    let src = include_str!("../../../tests/run/comptime_args.dx");
    let output = ir(src).unwrap();
    assert_eq!(output.matches("define internal i32 @first.").count(), 1);
    assert_eq!(
        output.matches("define internal i8 @check_field.").count(),
        3
    );
    assert!(!output.contains("call i64 @next"));
    let bad = src.replace("1 + 1", "1 + 2");
    let error = ir(&bad).unwrap_err();
    assert!(
        error.contains("E0604 comptime argument conflicts"),
        "{error}"
    );
    let bad = src.replace("comptime { N }", "comptime { N + 1 }");
    let error = ir(&bad).unwrap_err();
    assert!(
        error.contains("E0604 comptime argument conflicts"),
        "{error}"
    );
}

#[test]
fn generic_literals_use_the_declared_width_and_preserve_suffixes() {
    let source = r#"
        struct Marker<comptime V: f32> { code: i32 }
        fn Tagged(comptime V: f32) -> type { Marker<V> }
        fn read<comptime V: f32>(tag: Marker<V>) -> i32 { tag.code }
        fn main() -> i32 {
            let tag: Tagged(-0.5) = Marker::<-0.5>(42);
            read::<-0.5>(tag);
            read::<-0.5f32>(Marker::<-0.5f32>(42))
        }
    "#;
    let output = ir(source).unwrap();
    assert_eq!(output.matches("define internal i32 @read.").count(), 1);
    for (ty, value, error) in [
        ("f32", "1e39", "E0003"),
        ("f32", "1.0f64", "E0604"),
        ("i64", "1i32", "E0604"),
        ("i64", "9223372036854775808", "E0003"),
        ("u8", "256", "E0003"),
        ("u8", "-1", "E0003"),
    ] {
        let src = format!("fn f<comptime V: {ty}>() {{}} fn main()->i32{{ f::<{value}>(); 42 }}");
        let msg = ir(&src).unwrap_err();
        assert!(msg.contains(error), "{src}: {msg}");
    }
}

#[test]
fn dependent_results_preserve_forwarded_parameters_and_check_inferred_values() {
    let src = r#"
        struct Tag<comptime N: usize> { n: usize }
        fn make<comptime N: usize>() -> Tag<N> { Tag::<N>(N) }
        fn forward<comptime N: usize>() -> usize {
            let tag = make::<comptime { N }>();
            tag.n
        }
        fn main() -> i32 {
            let tag: Tag<2> = make::<comptime { 1 + 1 }>();
            assert(tag.n == 2);
            i32(forward::<42>())
        }
    "#;
    ir(src).unwrap();
    let bad = src.replace("Tag<2>", "Tag<3>");
    let err = ir(&bad).unwrap_err();
    assert!(err.contains("E0604 comptime argument conflicts"), "{err}");
}

#[test]
fn comptime_arguments_are_evaluated_only_for_selected_calls() {
    let src = r#"
        comptime fn never<T>() -> i32 { never::<T>() }
        fn choice<comptime TAKE: bool, comptime N: i32>() -> i32 {
            comptime if TAKE { N } else { choice::<true, comptime { never::<i32>() }>() }
        }
        fn main() -> i32 { choice::<true, comptime { let n = 21; n * 2 }>() }
    "#;
    let output = ir(src).unwrap();
    assert!(!output.contains("@never"));
    let bad = src.replace("true, comptime { let", "false, comptime { let");
    assert!(ir(&bad).unwrap_err().contains("E0603"));
}

#[test]
fn comptime_syntax_has_one_form_per_operation() {
    for (src, message) in [
        ("fn f(comptime n:i32) {}", "generic list"),
        ("comptime fn f(x:i32, comptime n:i32) {}", "generic list"),
        ("fn f(comptime T:type, x:T) {}", "generic list"),
        (
            "fn f<comptime T:type>(x:T) {}",
            "declare a type parameter as T",
        ),
        (
            "struct S<comptime T:type>{ x:T }",
            "declare a type parameter as T",
        ),
        ("fn f(){ comptime(1); }", "expected 'comptime {"),
        ("fn f(){ comptime 1; }", "expected 'comptime {"),
        ("fn f(){ if comptime true {} }", "use 'comptime if'"),
        ("fn f(){ if comptime { true } {} }", "use 'comptime if'"),
        ("if comptime build::debug { fn f(){} }", "use 'comptime if'"),
        ("fn comptime(x:i32) {}", "reserved keyword"),
        ("fn f() { let comptime = 42; }", "reserved keyword"),
        ("struct S { comptime:i32 }", "reserved keyword"),
        ("fn f<T>() {} fn g(){ f::<comptime { 1 }>(); }", "E0604"),
    ] {
        let error = ir(&format!("{src} fn main()->i32{{42}}")).unwrap_err();
        assert!(error.contains(message), "{src}: {error}");
    }
    ir(r#"
        comptime fn even(x: i32) -> bool { x % 2 == 0 }
        fn read(p: *const i32) -> i32 { *p }
        fn pick(ok: bool) -> i32 {
            let enabled = comptime { even(2) };
            if enabled && ok { 42 } else { 0 }
        }
        fn main() -> i32 { pick(true) }
    "#)
    .unwrap();
    let err =
        ir("fn f(x:bool) { comptime if true && x {} } fn main()->i32{f(true);42}").unwrap_err();
    assert!(err.contains("E0601 runtime variable"), "{err}");
}

#[test]
fn prune_before_request_and_bound_expansion() {
    let src = "fn step<comptime n:i32>(x:i32)->i32{comptime if n==0{x}else{step::<comptime { n-1 }>(x+1)}} fn main()->i32{step::<2>(40)}";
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
            comptime for field in #fields(Pair<i32>){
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
            "fn f<comptime n:i32>()->i32{n} fn main()->i32{let v=1;f::<comptime { v }>()}",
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
        ("fn main()->i32{comptime { i32(usize(0)-1) }}", "E0601"),
        (
            "fn main()->i32{comptime for f in #fields(i32){};0}",
            "E0604",
        ),
        ("fn main()->i32{size_of::<3>()}", "E0604"),
        (
            "fn f<comptime n:i32>()->i32{n}fn main()->i32{f::<comptime { false }>()}",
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
        fn inc<T,comptime n:i32>(x:T)->i32{
            comptime {let k=size_of::<T>();k+n}
        }
        fn main()->i32{inc::<i32,comptime { 1 }>(2)+inc::<i32,1>(3)}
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
        ("comptime { i64(9223372036854775808.0) }", "E0601"),
        ("comptime { i64(0.0 / 0.0) }", "E0601"),
        ("comptime { u32(-1) }", "E0601"),
        ("comptime { u32(1.0 / 0.0) }", "E0601"),
        ("comptime { i64(0xffff_ffff_ffff_ffffu64) }", "E0601"),
        ("comptime { -9223372036854775808i64 / -1 }", "E0601"),
        ("comptime { 10u32 >> 32 }", "E0601"),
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
        ("comptime { math::clamp(0.0, 2, 1) }", "E0601"),
        ("comptime { math::clamp(0.0, 0, 0.0/0.0) }", "E0601"),
    ] {
        let msg = ir(&format!(
            "import std::math; fn main()->i32{{let n={expr};42}}"
        ))
        .unwrap_err();
        assert!(msg.contains(code), "{expr}: {msg}");
    }
}

#[test]
fn specialized_fields_are_checked_after_substitution() {
    ir(r#"
        struct Pair<T>{a:T,b:bool}
        #[specialize]
        fn make<T:Move>()->T{
            comptime if #same_type::<T,i32>() {42}
            else comptime if #same_type::<T,bool>() {true}
            else {comptime init f in #fields(T){make::<#field_type(f)>()}}
        }
        #[specialize]
        fn total<T>(x:&T)->i32{
            comptime if #same_type::<T,i32>() {*x}
            else comptime if #same_type::<T,bool>() {0}
            else {
                let mut sum=0;
                comptime for f in #fields(T){sum+=total(#field_ref(f,x));}
                sum
            }
        }
        fn main()->i32{let pair=make::<Pair<i32>>();total(&pair)}
    "#)
    .unwrap();
    for (src, code) in [
        ("fn main()->i32{comptime for f in fields(i32){} 0}", "E0002"),
        (
            "#[specialize] comptime fn f<T>()->i32{0}fn main()->i32{0}",
            "E0604",
        ),
        (
            "struct A{x:bool} #[specialize] fn make<T:Move>()->T{comptime init f in #fields(T){1}} fn main()->i32{let a=make::<A>();0}",
            "E0604",
        ),
        (
            "struct A{x:i32} #[specialize] fn f<T>(x:&T){comptime for field in #fields(T){let y=1;let z=#field_ref(field,y);}} fn main()->i32{let a=A(1);f(&a);0}",
            "E0604",
        ),
        (
            "#[specialize] fn f<T>()->i32{1}fn g<T>()->i32{f::<T>()}fn main()->i32{g::<i32>()}",
            "E0604",
        ),
    ] {
        let err = ir(src).unwrap_err();
        assert!(err.contains(code), "{err}");
    }
}

#[test]
fn attribute_syntax_and_expansion_errors() {
    for fields in [
        r#"#[db(column = "x")] #[db(column = "y")] a:i32"#,
        r#"#[db(pk, pk)] a:i32"#,
        r#"#[marker] #[marker] a:i32"#,
        r#"#[db(column = 12)] a:i32"#,
    ] {
        let err = ir(&format!("struct A{{{fields}}} fn main()->i32{{0}}")).unwrap_err();
        assert!(err.contains("E0606"), "{err}");
    }
    for (fields, query) in [
        (
            r#"#[db(column = "b")] a:i32, b:i32"#,
            r#"#unique(#attr(f,"db","column",f.name))"#,
        ),
        ("a:i32,b:i32", r#"#unique("fixed")"#),
        ("a:i32", "#unique(f.index)"),
        ("a:i32", "#unique()"),
        (r#"#[db(flag)] a:i32"#, r#"#attr(f,"db","flag")"#),
        ("a:i32", r#"#attr(f,"db","column")"#),
        ("a:i32", r#"#has_attr(f,f.name)"#),
    ] {
        let src = format!(
            "struct A{{{fields}}} #[specialize] fn inspect<T>(){{comptime for f in #fields(T){{let v={query};}}}} fn main()->i32{{inspect::<A>();0}}"
        );
        let err = ir(&src).unwrap_err();
        assert!(err.contains("E0606"), "{err}");
    }
}

#[test]
fn uniqueness_is_opt_in_and_scoped_to_the_innermost_expansion() {
    ir(
        r#"struct A { #[ui(label="shared")] a:i32, #[ui(label="shared")] b:i32 }
        #[specialize] fn inspect<T>(){
            comptime for f in #fields(T){
                let label = #attr(f,"ui","label");
                let name = #unique(f.name);
                comptime for g in #fields(T){
                    let inner = #unique(g.name);
                }
                let again = #unique(f.name);
            }
        }
        fn main()->i32{inspect::<A>();0}"#,
    )
    .unwrap();
    let err = ir(r#"fn main()->i32{let v=#unique("outside");0}"#).unwrap_err();
    assert!(err.contains("E0606"), "{err}");
}

#[test]
fn serde_checks_effective_names_at_instantiation() {
    for fields in [
        r#"#[serde(rename = "b")] pub a:i32, pub b:i32"#,
        r#"pub a:i32, #[serde(rename = "a")] pub b:i32"#,
        r#"#[serde(rename = "x")] pub a:i32, #[serde(rename = "x")] pub b:i32"#,
        r#"#[serde(rename)] pub a:i32, pub b:i32"#,
    ] {
        for call in [r#"json::encode(&A(1,2))"#, r#"json::decode::<A>("{}")"#] {
            let src = format!(
                "import std::encoding::json;struct A{{{fields}}}fn main()->i32{{let v={call};0}}"
            );
            let err = ir(&src).unwrap_err();
            assert!(err.contains("E0606"), "{err}");
        }
    }
}

#[test]
fn unqueried_field_metadata_is_not_emitted() {
    let output = ir(r#"struct A {#[custom(label="unused")] x:i32}
        #[specialize] fn inspect<T>()->i32{
            comptime for f in #fields(T){
                comptime if #has_attr(f,"custom","label"){assert(f.name.len()==1);}
            }
            42
        }
        fn main()->i32{inspect::<A>()}"#)
    .unwrap();
    assert!(!output.contains(r"=E=;54"));
}
