use deox_compiler::{Timer, compile};
fn ir(s: &str) -> Result<String, String> {
    compile(s, "input.dx", false, &mut Timer::new(false))
}

#[test]
fn type_indices_preserve_discovery_order_across_growth() {
    use deox_compiler::syntax::{Ty, Types};
    let types = Types::default();
    for i in 0..128 {
        let ty = Ty::Struct(i);
        assert_eq!(types.intern(ty), i);
        assert_eq!(types.app(3, vec![ty, Ty::Bool]), Ty::App(3, i));
    }
    for i in (0..128).rev() {
        let ty = Ty::Struct(i);
        assert_eq!(types.elem(i), ty);
        assert_eq!(types.intern(ty), i);
        let args = vec![ty, Ty::Bool];
        let specialization = types.app(7, args.clone());
        assert_eq!(specialization, Ty::App(7, i));
        assert_eq!(types.args(specialization), args);
    }
}

#[test]
fn forward_record_names_and_duplicate_declarations() {
    let mut src = String::from("fn read(x:&R99)->i32{x.n}\n");
    for i in 0..100 {
        src += &format!("struct R{i}{{n:i32}}\n");
    }
    src += "fn main()->i32{let x=R99(42);read(&x)}";
    assert!(ir(&src).unwrap().contains("@read"));
    for declaration in ["enum R0{A}", "struct R99{}", "type R42 = i32;"] {
        let error = ir(&format!("{src} {declaration}")).unwrap_err();
        assert!(error.contains("E0107 duplicate type"), "{error}");
    }
}

#[test]
fn diagnostics() {
    for (name, at) in [
        ("immutable", "3:5: E0101"),
        ("name", "2:5: E0102"),
        ("arg", "2:7: E0103"),
        ("cond", "2:8: E0104"),
        ("branches", "2:26: E0105"),
        ("missing", "3:1: E0106"),
        ("invalid", "2:5: E0001"),
        ("truncated", "3:1: E0002"),
    ] {
        let src = std::fs::read_to_string(format!("../../tests/fail/{name}.dx")).unwrap();
        let error = ir(&src).unwrap_err();
        assert!(error.contains(at), "{name}: {error}");
    }
}
#[test]
fn rejected_syntax_and_types() {
    for body in [
        "return 1",
        "1 == 1 == true",
        "2147483648",
        "if true {1}",
        "let x=1; let x=2; x",
        "let x=1; (x=2)",
        "true + 1",
        "true == 1",
        "let mut a=1; a=true; a",
        "1\n2",
        "let 名=1; 1",
        "main(1)",
        "let 1a=2;1",
        "return false;",
        "1 2",
        "let x=1; if true {let y=1; y} else {y}",
    ] {
        assert!(ir(&format!("fn main()->i32{{{body}}}")).is_err(), "{body}")
    }
    for s in [
        "",
        "fn main()->bool{true}",
        "fn main(a:i32)->i32{a}",
        "fn main()->i32{1} fn main()->i32{2}",
        "#[inline] fn main()->i32{1}",
        "fn main(){0}",
    ] {
        assert!(ir(s).is_err(), "{s}")
    }
}
#[test]
fn wrapping_and_linkage() {
    let s = ir(include_str!("../../../tests/run/wrap.dx")).unwrap();
    assert!(s.contains("add i32") && !s.contains("nsw") && !s.contains("nuw"));
    let s = ir(include_str!("../../../examples/pick.dx")).unwrap();
    assert!(s.contains("define internal i32 @pick") && s.contains("define i32 @main"));
}
#[test]
fn comments_and_multiline() {
    ir("fn main()->i32 {\r\nlet _a2 =\r\n(1 // 中文\r\n+ 2);\r\n_a2\r\n}").unwrap();
}

#[test]
fn whitespace_does_not_end_statements_or_expressions() {
    let src = include_str!("../../../tests/run/semicolons.dx");
    let baseline = ir(src).unwrap();
    for variant in [src.replace('\n', " "), src.replace('\n', "\r\n")] {
        assert_eq!(ir(&variant).unwrap(), baseline);
    }
    for expr in ["42 - 2", "42\n- 2", "42 -\n2", "42 // comment\n - 2"] {
        let src = format!("fn main()->i32 {{ let x = {expr}; x }}");
        assert_eq!(
            ir(&src).unwrap(),
            ir("fn main()->i32 {let x=42-2; x}").unwrap()
        );
    }
}

#[test]
fn simple_statements_end_with_a_semicolon_even_before_a_closing_brace() {
    for stmt in [
        "let x = 1",
        "let x = if true { 42 } else { 0 }",
        "let x = match core::Option::Some(1) {core::Option::Some(n) => n, core::Option::None => 0}",
        "let x = try::<core::Option<i32>> { 42 }",
        "let core::Option::Some(x) = core::Option::Some(1) else { return; }",
        "let mut x = 0; x = if true { 42 } else { 0 }",
        "let mut x = 0; x += 1",
        "let mut x = 0; *(&mut x) = 1",
        "let mut a = [0]; a[0] = 1",
        "let f = [] || { 1 }",
        "return ()",
    ] {
        for suffix in ["", "\nassert(true);"] {
            let program = |semi| {
                format!("import std::core;fn f(){{ {stmt}{semi}{suffix} }}fn main()->i32{{42}}")
            };
            let err = ir(&program("")).unwrap_err();
            assert!(err.contains("E0002 expected ';'"), "{stmt}: {err}");
            ir(&program(";")).unwrap_or_else(|e| panic!("{stmt}: {e}"));
        }
    }
    for jump in ["break", "continue", "return"] {
        let src = format!("fn main()->i32 {{ while false {{ {jump} }} 42 }}");
        assert!(ir(&src).unwrap_err().contains("expected ';'"));
    }
    let err = ir("fn main()->i32 {\n    let n = 42  // missing\n    n\n}").unwrap_err();
    assert!(err.contains("input.dx:2:15: E0002 expected ';'"), "{err}");
}

#[test]
fn declarations_and_match_arms_have_explicit_boundaries() {
    for (src, expected) in [
        ("import std::core", "input.dx:1:17: E0506 expected ';'"),
        (
            "import std::core as c\nfn main()->i32{42}",
            "input.dx:1:22: E0506 expected ';'",
        ),
        ("type Count = i32\nfn main()->i32{42}", "E0002 expected ';'"),
        (
            "extern \"C\" {\n    type File\n}\nfn main()->i32{42}",
            "input.dx:2:14: E0002 expected ';'",
        ),
        (
            "extern \"C\" fn draw()\nfn main()->i32{42}",
            "input.dx:1:21: E0002 expected ';'",
        ),
        (
            "trait Draw { fn draw(&self) } fn main()->i32{42}",
            "E0002 expected ';'",
        ),
        (
            "enum E{A,B} fn main()->i32{match E::A(){E::A=>1\nE::B=>2}}",
            "E0002 expected ','",
        ),
    ] {
        let err = ir(src).unwrap_err();
        assert!(err.contains(expected), "{src}: {err}");
    }
    ir("enum E{A,B} fn main()->i32{match E::A(){E::A=>{42} E::B=>0}}").unwrap();
}

#[test]
fn only_standalone_blocks_and_trailing_calls_may_omit_a_separator() {
    let program = |body: &str| {
        format!(
            r#"
        import std::core;
        #[trailing] fn apply(f:impl Fn()->i32)->i32 {{ f() }}
        struct Point {{ x:i32 }}
        #[trailing] fn point(f:impl Fn()->i32)->Point {{ Point {{ x:f() }} }}
        fn main()->i32 {{ let mut n = 0; {body}
            42
        }}
    "#
        )
    };
    for expr in [
        "if true { n = 1; }",
        "if let core::Option::Some(x) = core::Option::Some(1) { n = x; }",
        "for i in 0..1 { n += 1; }",
        "while false { break; }",
        "apply() [] || { 1 }",
        "comptime { assert(true); }",
    ] {
        ir(&program(expr)).unwrap_or_else(|e| panic!("{expr}: {e}"));
        ir(&program(&format!("{expr};"))).unwrap();
    }
    for expr in [
        "if true { 1 } else { 2 }",
        "if let core::Option::Some(x) = core::Option::Some(1) { x } else { 2 }",
        "match core::Option::Some(1) {core::Option::Some(n) => n, core::Option::None => 0}",
        "try::<core::Option<i32>> { 42 }",
        "comptime { 42 }",
    ] {
        let err = ir(&program(expr)).unwrap_err();
        assert!(err.contains("add ';' to discard"), "{expr}: {err}");
        ir(&program(&format!("{expr};"))).unwrap_or_else(|e| panic!("{expr}: {e}"));
    }
    let err = ir("fn main()->i32 {if true { 44 } else { 0 } - 2}").unwrap_err();
    assert!(err.contains("parenthesize the block"), "{err}");
    ir("fn main()->i32 {(if true { 44 } else { 0 }) - 2}").unwrap();
    for expr in [
        "let x = apply() [] || { 1 }",
        "n = apply() [] || { 1 }",
        "point() [] || { 1 }.x",
        "if true { Point { x: 0 } } else { Point { x: 1 } }.x",
        "apply([] || { 1 })",
        "assert(true)",
        "Point { x: 0 }",
        "(if true { 1 } else { 2 })",
        "true && if true { true } else { false }",
    ] {
        let err = ir(&program(expr)).unwrap_err();
        assert!(err.contains("expected ';'"), "{expr}: {err}");
        ir(&program(&format!("{expr};"))).unwrap_or_else(|e| panic!("{expr}: {e}"));
    }
}

#[test]
fn final_unit_statements_reuse_the_block_destination() {
    let program = |semi| {
        format!(
            "fn effect() {{ assert(true){semi} }}
             fn draw(ready:bool) {{ if ready {{ effect(){semi} }} else {{ effect(){semi} }}{semi} }}
             fn main()->i32 {{ draw(true); 42 }}"
        )
    };
    assert_eq!(ir(&program("")).unwrap(), ir(&program(";")).unwrap());
    for body in ["42;", "if true {42} else {1};"] {
        let err = ir(&format!("fn main()->i32 {{ {body} }}")).unwrap_err();
        assert!(err.contains("E0106"), "{err}");
    }
}

#[test]
fn excessive_depth_has_a_diagnostic() {
    let nested = format!("{}1{}", "(".repeat(200), ")".repeat(200));
    let chain = format!("({}1){}", "1+".repeat(80), "+1".repeat(80));
    for expr in [nested, chain] {
        let source = format!("fn main()->i32{{{expr}}}");
        assert!(ir(&source).unwrap_err().contains("too deep"));
    }
}

#[test]
fn deep_well_typed_expression() {
    let sum = "1+".repeat(125) + "1";
    let src = format!("fn main()->i32{{{sum}}}");
    assert!(ir(&src).is_ok());
    let nested = "if true {".repeat(90) + "0" + &"}else{0}".repeat(90);
    assert!(ir(&format!("fn main()->i32{{{nested}}}")).is_ok());
}

#[test]
fn incremental_ir_matches_fresh_ir_and_falls_back_on_semantic_changes() {
    use deox_compiler::{FrontendCache, Sources};
    use std::sync::Mutex;

    #[derive(Default)]
    struct Store(Mutex<Option<Vec<u8>>>);
    impl FrontendCache for Store {
        fn load(&self) -> Option<Vec<u8>> {
            self.0.lock().unwrap().clone()
        }
        fn publish(&self, data: &[u8]) {
            *self.0.lock().unwrap() = Some(data.to_vec());
        }
    }
    let cache = Store::default();
    let baseline = "import std::memory as mem;
fn twice(x:i32)->i32{x*2}
fn main()->i32{
    let mut v=mem::Vec::<i32>::new();
    v.push(twice(21));
    v[0]
}";
    let compare = |src: &str| {
        let sources = Sources::configured("incremental.dx", src, true, false).unwrap();
        let clean = sources.native_ir(&mut Timer::new(false), false, false);
        let reused = sources.incremental_ir(&mut Timer::new(false), &cache);
        assert_eq!(clean, reused);
        clean
    };
    let original = compare(baseline).unwrap();
    let snapshot = cache.load().unwrap();
    for edit in ["x*3", "x+100", "if x>1 {x} else {0}"] {
        let updated = compare(&baseline.replace("x*2", edit)).unwrap();
        assert_ne!(original, updated);
        assert_eq!(cache.load().unwrap(), snapshot);
    }
    let moved = baseline.replace("v[0]", "let consumed=v; v[0]");
    assert!(compare(&moved).unwrap_err().contains("E0201"));
    assert_eq!(cache.load().unwrap(), snapshot);
    let changed = baseline.replace("twice", "double");
    compare(&changed).unwrap();
    assert_ne!(cache.load().unwrap(), snapshot);
}

#[test]
fn associated_types_and_static_return_bounds() {
    let src = r#"
trait Source { type Item; fn value(&self) -> Self::Item; }
struct One<T> { item: T }
impl<T: Copy> Source for One<T> {
    type Item = T;
    fn value(&self) -> Self::Item { self.item }
}
fn read<T, S: Source<Item = T>>(source: S) -> S::Item { source.value() }
fn main() -> i32 { read(make()) }
fn make() -> impl Source<Item = i32> { one() }
fn one() -> impl Source<Item = i32> { One(42) }
"#;
    ir(src).unwrap();
    for (from, to, message) in [
        ("type Item = T;", "", "unknown associated type"),
        (
            "type Item = T;",
            "type Item = bool;",
            "associated type mismatch",
        ),
        ("Item = i32", "Item = bool", "associated type mismatch"),
        ("Item = T>", "Bad = T>", "associated type"),
        (
            "type Item;",
            "type Item; type Item;",
            "duplicate associated type",
        ),
        ("One(42)", "42", "no implementation"),
    ] {
        let err = ir(&src.replace(from, to)).unwrap_err();
        assert!(err.contains(message), "{err}");
    }
}
