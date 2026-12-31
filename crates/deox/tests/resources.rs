use deox_compiler::{Timer, compile_with};
use std::{fs, process::Command};
const PRE: &str = "struct R { id:i32 }
impl Drop for R { fn drop(self){ trace(self.id) } }
fn take(a:R)->() {}
";

fn program(body: &str) -> String {
    format!("{PRE}fn main()->i32 {{\n{body}\n42\n}}")
}
fn ir(src: &str) -> Result<String, String> {
    compile_with(src, "case.dx", false, &mut Timer::new(false), true)
}
fn run(name: &str, src: &str, expected: &[i32]) {
    let dir = std::env::temp_dir().join(format!("deox-{name}-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let input = dir.join("input.dx");
    fs::write(&input, src).unwrap();
    let out = dir.join("a.out");
    for opt in ["-O0", "-O2"] {
        let status = Command::new(env!("CARGO_BIN_EXE_deox"))
            .arg("build")
            .arg(&input)
            .args(["--test-trace", opt, "-o"])
            .arg(&out)
            .status()
            .unwrap();
        assert!(status.success(), "{name} {opt}");
        let result = Command::new(&out).output().unwrap();
        assert_eq!(result.status.code(), Some(42));
        let log = String::from_utf8(result.stdout).unwrap();
        let values = log
            .lines()
            .map(|n| n.parse::<i32>().unwrap())
            .collect::<Vec<_>>();
        assert_eq!(values, expected, "{name} {opt}")
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn empty_destructors_do_not_make_values_copyable_or_hide_nested_drop_hooks() {
    let src = "
        struct Leaf { n:i32 }
        struct Wrapper { value:Leaf }
        fn consume(w:Wrapper)->i32 { w.value.n }
        fn main()->i32 { let w=Wrapper(Leaf(42)); consume(w) }
    ";
    let sources = deox_compiler::Sources::load("empty.dx", src).unwrap();
    let code = sources.llvm_ir(&mut Timer::new(false), false).unwrap();
    assert!(!code.contains("@destroy."), "{code}");
    assert!(
        ir(&src.replace("consume(w)", "consume(w)+consume(w)"))
            .unwrap_err()
            .contains("E0201")
    );
    run("empty_drop", src, &[]);
    let nested = format!(
        "import std::memory as mem; {PRE}
         struct Leaf {{ n:i32 }}
         struct Pair {{ a:Leaf, b:R }}
         enum Maybe {{ Empty, Value(Pair) }}
         struct Wrapper {{ value:Maybe }}
         fn main()->i32 {{
             let mut v=mem::Vec::<Wrapper>::new();
             v.push(Wrapper(Maybe::Value(Pair(Leaf(1), R(10)))));
             v.push(Wrapper(Maybe::Empty()));
             v.push(Wrapper(Maybe::Value(Pair(Leaf(2), R(20)))));
             42
         }}"
    );
    run("nested_drop", &nested, &[20, 10]);
}

#[test]
fn move_and_cleanup() {
    let cases = [
        ("transfer", "let a=R(1); let b=a;", &[1][..]),
        ("early", "let a=R(1); let b=R(2); return 42;", &[2, 1]),
        (
            "replace",
            "let mut a=R(1); a=if true {trace(7); R(2)} else {R(3)}; trace(9);",
            &[7, 1, 9, 2],
        ),
        ("reinit", "let mut a=R(1); take(a); a=R(2);", &[1, 2]),
        ("temps", "let x=R(1).id + R(2).id; trace(x);", &[2, 1, 3]),
        (
            "nested",
            "let outer=R(1); while true { let a=R(2); while true {let b=R(3); break;}; trace(4); break; }",
            &[3, 4, 2, 1],
        ),
        (
            "jump",
            "let a=R(1); let b=R(2); pair(a,if true {return 42;} else {b});",
            &[1, 2],
        ),
    ];
    for (name, body, expected) in cases {
        let src = program(body) + "\nfn pair(x:R,y:R)->(){}";
        assert!(!ir(&src).unwrap().contains("label %drop"));
        run(name, &src, expected)
    }
}
#[test]
fn flags_and_loops() {
    let src = include_str!("../../../examples/resources.dx");
    assert!(ir(src).unwrap().contains("label %drop"));
    run("flags", src, &[1, 9, 9, 1, 1, 2, 8]);
    run(
        "maybe_replace",
        &program("let mut a=R(1); if true {take(a)}; a=R(2);"),
        &[1, 2],
    );
}
#[test]
fn returns_fields_methods() {
    let src = format!(
        "{PRE}{}",
        r#"
 struct Pair { a:R,b:R }
 impl Drop for Pair { fn drop(self) { trace(self.a.id + self.b.id) } }
 impl R { fn get(self)->i32 { self.id } }
 struct P { x:i32 }
 impl Copy for P {}
 fn make(n:i32)->R {let x=R(n);return x;}
 fn main()->i32 {
    let p=P(21);
    let q=p;
    let r=make(5);
    trace(9);
    let pair=Pair { b: R(2), a: R(1) };
    trace(r.get());
    q.x+p.x
 }
 "#
    );
    run("fields", &src, &[9, 5, 5, 3, 1, 2])
}
#[test]
fn reject_moves() {
    for (body, code) in [
        ("let a=R(1); let b=a; trace(a.id);", "E0201"),
        ("let a=R(1); if true {take(a)}; take(a);", "E0202"),
        ("let a=R(1); while true {take(a)}", "E0202"),
        ("let a=R(1); while true {take(a); continue;}", "E0202"),
        ("let mut a=R(1); a=a;", "E0204"),
        ("let p=Pair(R(1)); take(p.a);", "E0204"),
        ("let a=R {};", "E0203"),
        ("break;", "E0205"),
        ("continue;", "E0205"),
    ] {
        let msg = ir(&(program(body) + "struct Pair {a:R}")).unwrap_err();
        assert!(msg.contains(code), "{body}: {msg}");
        if matches!(code, "E0201" | "E0202") {
            assert!(
                msg.contains("move at 5:") && msg.contains("case.dx:5:"),
                "{msg}"
            )
        }
    }
    for addition in [
        "impl Copy for R {}",
        "struct P{a:R} impl Copy for P{}",
        "struct Cycle {x:Cycle}",
        "struct F {x:F} impl Copy for F{}",
    ] {
        assert!(ir(&(program("") + addition)).unwrap_err().contains("E0203"))
    }
}
#[test]
fn generic_drop_hook() {
    let src = format!(
        "{PRE}{}",
        r#"
 struct Boxed<T>{id:i32, value:T}
 impl<T> Drop for Boxed<T>{ fn drop(self){trace(self.id)} }
 fn wrap<T>(x:T)->Boxed<T>{Boxed(9,x)}
 fn main()->i32{let p=wrap(R(1));let q=wrap(2);42}
 "#
    );
    run("generic_drop", &src, &[9, 9, 1])
}

#[test]
fn stackless_resume_and_cancel() {
    let src = format!(
        "{PRE}{}",
        r#"
async fn child(x:R)->i32 {
    let y=R(3);
    trace(8);
    yield_now();
    42
}
async fn parent(x:R, move_it:bool)->i32 {
    if move_it {take(x)}
    let first=R(1);
    child(R(2)).await
}
fn main()->i32 {
    let fresh=parent(R(4),false);
    let mut suspended=parent(R(5),true);
    poll(&mut suspended);
    trace(9);
    let mut complete=parent(R(6),false);
    poll(&mut complete);
    poll(&mut complete);
    poll(&mut complete);
    trace(7);
    result(&complete)
}"#
    );
    run(
        "cancellation",
        &src,
        &[5, 8, 9, 8, 3, 2, 1, 6, 7, 3, 2, 1, 4],
    );
}
#[test]
fn stackless_loop() {
    let src = include_str!("../../../examples/async.dx");
    let code = ir(src).unwrap();
    assert!(code.contains("switch i32 %state") && !code.contains("malloc"));
    run("stackless", src, &[]);
}
#[test]
fn coroutine_diagnostics() {
    for (body, err) in [
        ("let a=f(); let b=a", "E0702"),
        ("let mut a=f(); a=f()", "E0702"),
        ("let a=f(); poll(&mut a)", "E0301"),
        ("f().await", "E0701"),
        ("yield_now()", "E0701"),
        ("wait_for_wake()", "E0701"),
    ] {
        let src = format!("async fn f()->i32{{1}}fn main()->i32{{{body};42}}");
        assert!(ir(&src).unwrap_err().contains(err), "{body}");
    }
    let rec = "async fn f()->i32{f().await}fn main()->i32{42}";
    assert!(ir(rec).unwrap_err().contains("E0602"));
}

#[test]
fn immovable_destinations() {
    let src = r#"
#[immovable]
struct Fixed { id:i32 }
impl Drop for Fixed {fn drop(self){trace(self.id)}}
struct Wrap<T>{ item:T }
fn make(n:i32)->Fixed { Fixed(n) }
fn outer()->Wrap<Fixed>{ Wrap(make(42)) }
fn inspect<T>(x:&T)->i32 { 42 }
fn identity<T:Move>(x:T)->T{x}
fn main()->i32{
  let x=outer();
  identity(inspect(&x.item))
}"#;
    assert!(
        ir(src)
            .unwrap()
            .contains("define internal void @make(ptr %l0")
    );
    run("fixed", src, &[42]);
    for (body, msg) in [
        ("let x=outer();let y=x", "E0702"),
        ("let mut x=make(1);x=make(2)", "E0702"),
        ("let x=make(1);let y=Wrap(x)", "E0702"),
        ("let x=identity(make(1))", "E0402"),
        ("let x=Storage(make(1))", "E0402"),
    ] {
        let s = format!(
            "{}struct Storage<T:Move>{{x:T}}fn main()->i32{{{body};42}}",
            src.split("fn main").next().unwrap()
        );
        assert!(ir(&s).unwrap_err().contains(msg), "{body}");
    }
}

#[test]
fn trailing_ownership_and_async() {
    let src = format!(
        "{PRE}{}",
        r#"
#[trailing]
fn once(f:impl Fn()->i32)->i32 { f() }
#[trailing]
fn run(x:R,f:impl Fn(&R)->i32)->i32 { return f(&x); }
async fn task()->i32 {
    let value=R(1);
    let work=[move value] || {value.id};
    yield_now();
    let n=once(work);
    run(R(2)) [n] |r| {r.id + n + 39}
}
fn main()->i32 {
    let mut a=task();
    poll(&mut a);
    trace(9);
    poll(&mut a);
    result(&a)
}"#
    );
    run("lambda-async", &src, &[9, 1, 2]);
    let bad = format!(
        "{PRE}{}",
        r#"
#[trailing]
fn twice(f:impl Fn()){f();f()}
fn main()->i32 {let r=R(1);twice() [move r] || {take(r)};42}"#
    );
    assert!(ir(&bad).unwrap_err().contains("E0803"));
}

#[test]
fn try_cleanup() {
    let src = format!(
        "import std::core;{PRE}{}",
        r#"
fn attempt(fail:bool)->core::Result<R,R>{
    if fail {return core::Result::<R,R>::Err(R(5));}
    core::Result::<R,R>::Ok(R(3))
}
fn work(fail:bool)->core::Result<i32,R>{
    let outer=R(1);
    let r=try {
        let inner=R(2);
        let value=attempt(fail)?;
        trace(8);
        value.id
    };
    trace(7);
    r
}
fn main()->i32{
    let a=work(true);
    let b=work(false);
    match a {core::Result::Err(ref x)=>x.id+37,core::Result::Ok(_)=>0}
}"#
    );
    run("try-drop", &src, &[2, 7, 1, 8, 3, 2, 7, 1, 5]);
}

#[test]
fn try_short_circuit_and_loop_edges() {
    let src = r#"
import std::core;
fn step(n:i32)->core::Option<i32>{
    trace(n);
    if n==2 {return core::Option::<i32>::None();}
    core::Option::Some(n)
}
fn main()->i32 {
    let mut i=0;
    let output=try {
        while i<5 {
            i=i+1;
            step(i)?;
            if i==1 {continue;}
            trace(8)
        }
        trace(9);
        0
    };
    trace(3);
    core::unwrap_or(output,42)
}"#;
    run("try-loop", src, &[1, 2, 3]);
}

#[test]
fn allocation_and_placement() {
    for (name, src) in [
        (
            "collections",
            include_str!("../../../examples/collections.dx"),
        ),
        ("owners", include_str!("../../../examples/owners.dx")),
        (
            "allocator",
            include_str!("../../../tests/memory/allocators.dx"),
        ),
        ("utf8", include_str!("../../../tests/memory/utf8.dx")),
        ("buffers", include_str!("../../../tests/memory/buffers.dx")),
        ("box", include_str!("../../../tests/memory/box.dx")),
        (
            "placement",
            include_str!("../../../tests/memory/placement.dx"),
        ),
        ("boxed-task", include_str!("../../../tests/memory/task.dx")),
    ] {
        let warnings =
            deox_compiler::check_source(src, "test.dx", &mut Timer::new(false), false).unwrap();
        assert!(warnings.is_empty(), "{name}: {warnings}");
        run(name, src, &[]);
    }
    run(
        "collection-ownership",
        include_str!("../../../tests/memory/collections.dx"),
        &[],
    );
    run(
        "heap-drop",
        include_str!("../../../tests/memory/drop.dx"),
        &[4, 3, 26, 17, 7, 9, 16, 6, 2, 1],
    );
}

#[test]
fn storage_rejections() {
    for (body, code) in [
        ("let v=mem::vec::<Fixed>()", "E0402"),
        ("let x=Fixed(1);let p=mem::boxed(x)", "E0702"),
        ("let x=mem::boxed(42);let y=x;let p=(&x).get()", "E0201"),
        ("let x=mem::string(\"hi\");let y=x;let n=x.len()", "E0201"),
        ("let p=mem::Box::<i32>(&mut x)", "E1001"),
        ("let v=mem::Vec::<i32>()", "E1001"),
        ("let x=mem::box_in(42)", "E1001"),
        ("let x=mem::vec_in::<i32>(42)", "E0103"),
        (
            "let mut v=mem::vec::<mem::String>();let s=mem::vec::<mem::String>();mem_append(&mut v,s.as_slice())",
            "E1001",
        ),
        (
            "let mut v=mem::vec::<u32>();mem_append(&mut v,\"oops\")",
            "E1001",
        ),
        (
            "let mut s=mem::string(\"hello\");let v=mem_view_mut(&mut s)",
            "E1001",
        ),
        ("let bytes=\"hi\";bytes[0]=u8(1)", "E0301"),
    ] {
        let src = format!(
            "import std::memory as mem;#[immovable] struct Fixed{{x:i32}}fn main()->i32{{{body};42}}"
        );
        let err = ir(&src).unwrap_err();
        assert!(err.contains(code), "{body}: {err}");
    }
    let stale = "import std::memory as mem;fn main()->i32{let mut v=mem::vec::<i32>();(&mut v).push(1);let view=(&v).as_slice();(&mut v).push(2);view[0]}";
    let warnings =
        deox_compiler::check_source(stale, "test.dx", &mut Timer::new(false), false).unwrap();
    assert!(warnings.contains("W0303"), "{warnings}");
}

#[test]
fn async_owned_results_transfer_once_and_drop_on_cancel() {
    let src = format!(
        "{PRE}{}",
        r#"
        async fn make(value:R)->R { yield_now(); value }
        struct Source{n:i32}
        impl Source {
            async fn fetch(&self)->R { make(R(self.n)).await }
        }
        async fn read()->i32 {
            let source=Source(5);
            let obj=source.fetch().await;
            obj.id+37
        }
        fn fresh(){let t=make(R(1));}
        fn pending(){let mut t=make(R(2));assert(!poll(&mut t))}
        fn ready(){
            let mut t=make(R(3));
            assert(!poll(&mut t));
            assert(poll(&mut t));
            assert(poll(&mut t))
        }
        fn consumed(){
            let mut t=make(R(4));
            assert(!poll(&mut t));
            assert(poll(&mut t));
            take(result(&mut t));
            trace(40)
        }
        fn main()->i32 {
            fresh();
            pending();
            ready();
            consumed();
            let mut t=read();
            assert(!poll(&mut t));
            assert(poll(&mut t));
            result(&t)
        }
    "#
    );
    run("owned-async", &src, &[1, 2, 3, 4, 40, 5]);
    for bad in [
        "async fn bad(a:&i32)->&i32 {a}",
        "struct View{p:&i32} async fn bad(a:&i32)->View {View(a)}",
        "#[immovable] struct Fixed{} async fn bad()->Fixed {Fixed()}",
        "#[export] async fn bad()->R {R(1)}",
    ] {
        let err = ir(&format!("{PRE}{bad} fn main()->i32{{42}}")).unwrap_err();
        assert!(err.contains("E0701"), "{err}");
    }
    let bad = format!(
        "{PRE}async fn make()->R{{R(1)}} fn main()->i32{{let mut t=make();poll(&mut t);take(result(&t));42}}"
    );
    assert!(ir(&bad).unwrap_err().contains("E0103"));
}

#[test]
fn select_owns_frames_and_drops_before_arm() {
    let src = format!(
        "{PRE}{}",
        r#"
async fn pending(resource:R)->i32 {
    let guard=R(8);
    wait_for_wake();
    100
}
async fn ready(resource:R)->R {resource}
async fn choose()->i32 {
    select {
        n = pending(R(1)) => n,
        value = ready(R(2)) => {
            trace(9);
            yield_now();
            value.id+40
        }
        _ = pending(R(3)) => 0,
    }
}
fn main()->i32 {
    let mut t=choose();
    assert(!poll(&mut t));
    trace(7);
    assert(poll(&mut t));
    result(&t)
}"#
    );
    assert!(!ir(&src).unwrap().contains("malloc"));
    run("select_cleanup", &src, &[3, 8, 1, 9, 7, 2]);
}

#[test]
fn select_cancel_and_loop() {
    let src = format!(
        "{PRE}{}",
        r#"
fn make(n:i32)->R {trace(n+10);R(n)}
async fn later(resource:R)->i32 {yield_now();resource.id}
async fn pair()->i32 {
    select {
        a = later(make(1)) => a,
        b = later(make(2)) => b,
    }
}
fn cancel() {
    let mut t=pair();
    assert(!poll(&mut t));
}
async fn race()->i32 {
    let mut sum=0;
    while sum<2 {
        let v=pair().await;
        sum+=v;
    }
    select {
        _ = later(R(3)) => {trace(9);}
        _ = later(R(4)) => {trace(0);}
    }
    sum+40
}
fn main()->i32 {
    cancel();
    trace(7);
    let mut t=race();
    let mut count=0;
    while !poll(&mut t) {count+=1;}
    assert(count==3);
    result(&t)
}"#
    );
    run(
        "select_loop",
        &src,
        &[11, 12, 2, 1, 7, 11, 12, 1, 2, 11, 12, 1, 2, 3, 4, 9],
    );
}

#[test]
fn select_is_contextual() {
    run(
        "select_context",
        r#"
fn select(n:i32)->bool {n==42}
async fn yes()->bool {true}
async fn test()->i32 {
    if (select {flag=yes()=>flag}) {42} else {0}
}
fn main()->i32 {
    let mut task=test();
    assert(poll(&mut task));
    let select=select(result(&task));
    if select {42} else {1}
}
"#,
        &[],
    );
}

#[test]
fn select_diagnostics() {
    for (body, err) in [
        ("select {}", "E0702"),
        ("let t=f(); select { x=t => x }", "E0702"),
        ("select { x = 1 => x }", "E0702"),
        ("select { x = f().await => x }", "E0702"),
        ("select { x = f() => x, _ = f() => false }", "E0105"),
        ("select { x = f() => x, _ = f() => x }", "E0102"),
        ("select { x = f() => 1 y = f() => 2 }", "E0002"),
    ] {
        let src = format!(
            "async fn f()->i32{{1}}async fn test()->i32{{{body}}}fn main()->i32{{let t=test();42}}"
        );
        assert!(ir(&src).unwrap_err().contains(err), "{body}");
    }
    assert!(
        ir("async fn f()->i32{42} fn main()->i32{select {v=f()=>v}}")
            .unwrap_err()
            .contains("E0701")
    );
}

#[test]
fn else_if_chains() {
    run(
        "else_if",
        r#"
enum E { A(i32), B }
fn choose(x:E)->i32 {
    if false { 0 } else if let E::A(n) = x { n } else if true { 2 } else { 3 }
}
fn main()->i32 {
    let n = if true { 10 } else if true { 0 } else { 1 } + 2;
    if let E::A(x) = E::B() { trace(x); } else if n == 12 { trace(n); }
    n + choose(E::A(28)) + choose(E::B())
}
"#,
        &[12],
    );
}
