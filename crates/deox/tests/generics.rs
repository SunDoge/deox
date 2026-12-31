use deox_compiler::{Timer, compile};
use std::{fs, process::Command};
const HASH: &str = include_str!("../../../examples/hash.dx");
fn ir(src: &str) -> Result<String, String> {
    compile(src, "test.dx", false, &mut Timer::new(false))
}
fn run(label: &str, src: &str) -> String {
    let dir = std::env::temp_dir().join(format!("dx-gen-{label}-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let input = dir.join("test.dx");
    let exe = dir.join("test");
    fs::write(&input, src).unwrap();
    let mut metrics = String::new();
    for opt in ["-O0", "-O2"] {
        let result = Command::new(env!("CARGO_BIN_EXE_deox"))
            .arg("build")
            .arg(&input)
            .args([opt, "--timings", "-o"])
            .arg(&exe)
            .output()
            .unwrap();
        metrics = String::from_utf8(result.stderr).unwrap();
        assert!(result.status.success(), "{metrics}");
        assert_eq!(Command::new(&exe).status().unwrap().code(), Some(42));
    }
    fs::remove_dir_all(dir).unwrap();
    metrics
}
#[test]
fn nested_goals() {
    run("hash", HASH);
    let start = HASH.find("impl Hash for Image").unwrap();
    let end = HASH.find("impl<T").unwrap();
    let error = ir(&format!("{}{}", &HASH[..start], &HASH[end..])).unwrap_err();
    assert!(
        error.contains("Vec<Option<Image>>: Hash -> Option<Image>: Hash -> Image: Hash"),
        "{error}"
    );
}
#[test]
fn conflict_and_well_formedness() {
    for decl in [
        "impl<T> Hash for Vec<T>{ fn hash(&self)->u64{u64(0)} }",
        "impl<T> Hash for T {}",
        "impl Hash for Vec<Image> {}",
        "impl<T> Hash for Vec<Option<T>> {}",
        "type A=B type B=A",
        "fn unused<T>(x:&T)->u64{x.hash()}",
        "trait Bad{fn a(self)->i32; fn a(self)->i32}",
        "fn invalid<T>(x:T)->i32{let a=x;let b=x;0}",
        "struct Pair<A,B>{a:A,b:B} impl<T> Hash for Pair<T,T>{}",
        "trait Bad{fn a(&self)->i32;} impl Bad for Image {fn a(self)->i32{0}}",
    ] {
        assert!(ir(&format!("{HASH}\n{decl}")).is_err(), "{decl}")
    }
}
#[test]
fn qualified_methods_and_priority() {
    let base = r#"
 struct Data{x:i32}
 trait A{fn read(&self)->i32;}
 trait B{fn read(&self)->i32;}
 impl A for Data{fn read(&self)->i32{self.x}}
 impl B for Data{fn read(&self)->i32{2}}
 type Db=Data;
 fn get(x:&Db)->i32{x.read()}
 fn main()->i32{let d=Data(40);get(&d)}
 "#;
    assert!(ir(base).unwrap_err().contains("E0403"));
    run(
        "qualified",
        &base.replace("x.read()", "A::read(x)+B::read(x)"),
    );
    run(
        "inherent",
        &format!("{base} impl Data {{fn read(&self)->i32{{42}}}}"),
    );
}
#[test]
fn one_hundred_calls_one_body() {
    let calls = "digest(&x);".repeat(99);
    let src = format!(
        "trait Hash{{fn hash(&self)->i32;}} struct X{{n:i32}} impl Hash for X{{fn hash(&self)->i32{{self.n}}}} fn digest<T:Hash>(x:&T)->i32{{x.hash()}} fn main()->i32{{let x=X(42);{calls}digest::<X>(&x)}}"
    );
    let stats = run("count", &src);
    for line in [
        "generic bodies checked: 1",
        "instances: 1",
        "cache hits: 99",
    ] {
        assert!(stats.lines().any(|s| s == line), "{stats}")
    }
    assert_eq!(
        ir(&src)
            .unwrap()
            .matches("define internal i32 @digest.")
            .count(),
        1
    );
}
#[test]
fn expansion_limit() {
    let src = "struct Wrap<T>{x:T} fn f<T>(x:T)->i32{f(Wrap(x))} fn main()->i32{f(1)}";
    assert!(ir(src).unwrap_err().contains("E0404"));
}
#[test]
fn generic_copy_and_scalar_impl() {
    let src = r#"
 struct Pair<T>{left:T,right:T}
 impl<T:Copy> Copy for Pair<T>{}
 trait Count { fn count(&self)->i32; }
 impl Count for i32 { fn count(&self)->i32{*self} }
 fn twice<T:Copy>(x:T)->Pair<T>{Pair(x,x)}
 fn main()->i32{
 let a=twice(21);
 let b=a;
 (&a.left).count()+b.right
 }
 "#;
    run("copy", src);
    assert!(ir(&src.replace("impl<T:Copy>", "impl<T>")).is_err());
}
#[test]
fn generic_field_in_concrete_layout() {
    run(
        "layout",
        "struct Wrap<T>{x:T} struct Concrete{w:Wrap<i32>} fn main()->i32{let a=Concrete(Wrap(42));a.w.x}",
    );
}

#[test]
fn trailing_calls() {
    let example = include_str!("../../../examples/trailing.dx");
    run("trailing", example);
    let code = ir(example).unwrap();
    assert!(!code.contains("@map(") && !code.contains("malloc"));
    run(
        "nested-trailing",
        r#"
#[trailing]
fn pair(f:impl Fn(i32,i32)->i32)->i32 { f(40, f(1,1)) }
#[trailing]
fn once(f:impl Fn()->i32)->i32 { f() }
#[trailing]
fn forward(f:impl Fn()->i32)->i32 { once() [move f] || { f() } }
fn main()->i32 {
    let x=10;
    forward() [] || { pair() [] |x,y| { x+y } }
}"#,
    );
    run(
        "method-trailing",
        r#"
struct X{n:i32}
impl X {
    #[trailing]
    fn map(&self, f:impl Fn(i32)->i32)->i32{f(self.n)}
}
fn yes()->bool{true}
fn main()->i32{
    let x=X{n:40};
    while yes() {break;}
    if yes() { (&x).map() [] |v| { v+2 } } else { 0 }
}"#,
    );
    run(
        "infer-trailing",
        r#"
#[trailing]
fn convert<T,U>(value:T,f:impl Fn(T)->U)->U{f(value)}
fn main()->i32{
    if convert(5) [] |x| { x==5 } {42} else {0}
}"#,
    );
}
#[test]
fn require_trailing_attribute() {
    for src in [
        "fn plain()->i32{1} fn main()->i32{plain() {42}}",
        "fn plain(f:impl Fn()->i32)->i32{f()} fn main()->i32{plain() [] || {42}}",
        "#[trailing] fn bad()->i32{1} fn main()->i32{bad()}",
        "#[trailing] fn f(cb:impl Fn(i32)->i32)->i32{cb(1)} fn main()->i32{f() [] || {42}}",
        "#[trailing] fn f(cb:impl Fn(i32)->i32)->i32{cb(1)} fn main()->i32{f() [] |v| {true}}",
        "#[trailing] fn f(cb:impl Fn(i32)->i32)->i32{cb(true)} fn main()->i32{42}",
        "#[trailing] fn f(cb:fn()->i32)->i32{cb()} fn main()->i32{f() {42}}",
        "#[trailing] fn f(cb:impl Fn()->i32)->i32{cb()} fn main()->i32{f() {42}}",
    ] {
        let err = ir(src).unwrap_err();
        assert!(err.contains("E08"), "{src}: {err}");
    }
}

#[test]
fn try_blocks() {
    run("try-example", include_str!("../../../examples/try.dx"));
    run(
        "try-nested",
        r#"
import std::core;
fn pass<T,E>(r:core::Result<T,E>)->core::Result<T,E>{try {r?}}
fn inc(v:core::Option<i32>)->core::Option<i32>{
    let x=v?;
    core::Option::Some(x+1)
}
fn main()->i32{
    let x=try {
        let y=try { inc(core::Option::<i32>::None())? + 10 };
        let a=core::unwrap_or(y,40);
        pass(core::Result::<i32,i32>::Ok(a))?+2
    };
    match x { core::Result::Ok(n)=>n, core::Result::Err(_)=>0 }
}"#,
    );
    run(
        "try-inline",
        r#"
import std::core;
#[trailing]
fn apply(cb:impl Fn()->core::Result<i32,i32>)->core::Result<bool,i32>{
    let n=cb()?;
    core::Result::<bool,i32>::Ok(n==42)
}
fn main()->i32{
    let value=try {
        let b=apply() [] || { try {core::Result::<i32,i32>::Err(42)?} }?;
        if b {1} else {0}
    };
    match value {core::Result::Err(e)=>e, core::Result::Ok(_)=>0}
}"#,
    );
    run(
        "try-async",
        r#"
import std::core;
async fn task()->i32{
    let answer=try {
        let x=core::Option::Some(41)?;
        yield_now();
        x+1
    };
    core::unwrap_or(answer,0)
}
fn main()->i32{
    let mut t=task();
    poll(&mut t);
    poll(&mut t);
    result(&t)
}"#,
    );
    run(
        "try-hint",
        r#"
import std::core;
fn main()->i32{
    let ok=try::<core::Result<(),i32>> {};
    let x=try::<core::Option<i32>> {42};
    match ok {core::Result::Ok=>core::unwrap_or(x,0), core::Result::Err(_)=>0}
}"#,
    );
}
#[test]
fn try_type_errors() {
    for body in [
        "let x=try {1}",
        "let x=try {1?}",
        "let x=core::Option::Some(0)?",
        "let x=try {core::Option::Some(1)?+core::Result::<i32,i32>::Ok(0)?}",
        "let x=try {core::Result::<i32,bool>::Ok(1)?+core::Result::<i32,i32>::Ok(0)?}",
        "let x=try::<core::Option<bool>> {42}",
    ] {
        let e = ir(&format!("import std::core;fn main()->i32{{{body};42}}")).unwrap_err();
        assert!(e.contains("E0901"), "{body}: {e}");
    }
}

#[test]
fn trailing_is_an_ordinary_closure_argument() {
    let src = r#"
#[trailing]
fn save(f:impl Fn(i32)->i32)->impl Fn(i32)->i32 { f }
#[trailing]
fn run(f:impl FnMut()->i32)->i32 { f() }
fn flags()->[bool;2]{[false,true]}
fn main()->i32{
    let offset=2;
    let add=save() [offset] |n| {n+offset};
    let i:usize=0;
    assert(flags()[i] || true);
    run() [move add] || {add(40)}
}"#;
    let ordinary = src
        .replace(
            "save() [offset] |n| {n+offset}",
            "save([offset] |n| {n+offset})",
        )
        .replace(
            "run() [move add] || {add(40)}",
            "run([move add] || {add(40)})",
        );
    assert_eq!(ir(src).unwrap(), ir(&ordinary).unwrap());
    run("saved-trailing", src);
    run("saved-normal", &ordinary);
}

#[test]
fn numeric_bounds_share_specialization_and_ctfe() {
    let source = r#"
        import std::math;
        comptime fn twice<T:Number>(value:T)->T{value+value}
        comptime fn half<T:Float>(x:T)->T{x*0.5}
        fn literal<T:Number>()->T{256}
        fn main()->i32{
            assert(comptime { half(1f32) }==0.5);
            assert(comptime { math::clamp(42,0,12) }==12);
            i32(twice(21u32))
        }"#;
    let compile = |text: &str| {
        deox_compiler::compile(text, "num.dx", false, &mut deox_compiler::Timer::new(false))
    };
    compile(source).unwrap();
    for (body, code) in [
        ("twice(true)", "E0402"),
        ("half(1)", "E0402"),
        ("literal::<u8>()", "E0003"),
        ("math::min(false,true)", "E0402"),
    ] {
        let s = source.replace("i32(twice(21u32))", &format!("let bad={body};42"));
        let err = compile(&s).unwrap_err();
        assert!(err.contains(code), "{body}: {err}");
    }
    for expr in ["a & a", "a >> a", "a | a"] {
        let s = format!("fn invalid<T:Number>(a:T)->T{{{expr}}} fn main()->i32{{42}}");
        assert!(compile(&s).unwrap_err().contains("E0109"));
    }
}

#[test]
fn argument_impl_traits_are_independently_inferred() {
    run(
        "anonymous",
        r#"
        trait Key {fn value(&self)->i32;}
        impl Key for i32 {fn value(&self)->i32 {*self}}
        struct Record {n:i32}
        impl Key for Record {fn value(&self)->i32 {self.n}}
        fn sum<T: Key>(a:T, b:impl Key+Copy, c:impl Key)->i32 {
            let copied=b;
            a.value()+b.value()+copied.value()+c.value()
        }
        fn main()->i32 {sum::<i32>(12,10,Record(10))}
        "#,
    );
}

#[test]
fn postfix_await_chains_and_propagates_errors() {
    run(
        "postfix-await",
        r#"
import std::core;
struct Value{n:i32}
impl Value{
    fn add(&self,n:i32)->i32{self.n+n}
}
fn count(c:&mut i32)->i32{*c+=1;*c}
async fn request(x:i32)->core::Result<Value,i32>{
    yield_now();
    yield_now();
    if x==1 {core::Result::<Value,i32>::Ok(Value(40))}
    else {core::Result::<Value,i32>::Err(x)}
}
async fn read(x:i32)->core::Result<i32,i32>{
    let n=request(x)
        .await?
        .add(1);
    core::Result::<i32,i32>::Ok(n)
}
async fn value()->i32 {yield_now();1}
async fn test()->i32 {
    let mut c=0;
    let core::Result::Ok(n)=read(count(&mut c)).await else {return 1;};
    let core::Result::Err(e)=read(count(&mut c)).await else {return 2;};
    assert(c==2 && e==2);
    let mut a=value();
    let mut b=value();
    assert((&mut a).await==1);
    n+b.await
}
fn main()->i32{
    let mut task=test();
    let mut pending=0;
    while !poll(&mut task){pending+=1;}
    assert(pending==6);
    result(&task)
}"#,
    );
}

#[test]
fn await_is_only_a_postfix_operator() {
    for (body, hint) in [
        ("await(f())", "task.await"),
        ("await f()", "task.await"),
        ("f().await()", "without arguments"),
        ("f().await::<i32>()", "without arguments"),
        ("42.await", "E0701"),
        ("let a=f();a.await", "mutable receiver"),
        ("let await=42;await", "task.await"),
    ] {
        let src =
            format!("async fn f()->i32{{1}} async fn top()->i32{{{body}}} fn main()->i32{{42}}");
        let err = ir(&src).unwrap_err();
        assert!(err.contains(hint), "{body}: {err}");
    }
    assert!(
        ir("fn main()->i32{42.await}")
            .unwrap_err()
            .contains("E0701")
    );
}

#[test]
fn default_methods_and_where_clauses() {
    run(
        "defaults",
        r#"
        trait Score {
            fn raw(&self)->i32;
            fn score(&self)->i32 { self.raw()+1 }
        }
        struct A { x:i32 }
        impl Score for A {fn raw(&self)->i32 {self.x}}
        struct B { x:i32 }
        impl Score for B {
            fn raw(&self)->i32 {self.x}
            fn score(&self)->i32 {self.x+2}
        }
        struct Wrap<T> {x:T}
        impl<T> Score for Wrap<T> where T:Score {
            fn raw(&self)->i32 {self.x.score()}
        }
        fn sum<T,U>(a:&T,b:&U)->i32 where T:Score, U:Score, {
            a.score()+b.score()
        }
        fn main()->i32 {let x=Wrap::<A>(A(18));let y=B(20);sum(&x,&y)}
    "#,
    );
    for src in [
        "fn f<T>(x:T) where U:Copy {}",
        "fn f<T:Copy>(x:T) where T:Copy {}",
        "fn f<comptime N:usize>() where N:Copy {}",
        "trait A{fn n(&self)->i32;fn m(&self)->i32{1}} struct B{} impl A for B{}",
        "trait A{fn m(&self)->i32{1}} struct B{} impl A for B{fn m(&self)->bool{true}}",
    ] {
        let err = ir(&format!("{src} fn main()->i32{{0}}")).unwrap_err();
        assert!(err.contains("E0401"), "{err}");
    }
}
