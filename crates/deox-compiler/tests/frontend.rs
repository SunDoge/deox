use deox_compiler::{Timer, compile};
fn ir(s: &str) -> Result<String, String> {
    compile(s, "input.dx", false, &mut Timer::new(false))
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
        "return\n1",
        "1 == 1 == true",
        "2147483648",
        "if true {1}",
        "let x=1; let x=2; x",
        "let x=1; (x=2)",
        "true + 1",
        "true == 1",
        "let mut a=1; a=true; a",
        "1\n+ 2",
        "let 名=1; 1",
        "main(1)",
        "let 1a=2;1",
        "return false",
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
    ir("fn main()->i32 {\r\nlet _a2 =\r\n(1 // 中文\r\n+ 2)\r\n_a2\r\n}").unwrap();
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
