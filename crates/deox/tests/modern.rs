use std::{fs, os::unix::process::ExitStatusExt, process::Command};

fn native(label: &str, src: &str, trace: &str) {
    let dir = std::env::temp_dir().join(format!("dx-modern-{label}-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("main.dx"), src).unwrap();
    for opt in ["-O0", "-O2", "--sanitize=all"] {
        let result = Command::new(env!("CARGO_BIN_EXE_deox"))
            .current_dir(&dir)
            .args(["build", "main.dx", "--test-trace", opt, "-o", "app"])
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{label}: {}",
            String::from_utf8_lossy(&result.stderr)
        );
        let out = Command::new(dir.join("app"))
            .current_dir(&dir)
            .output()
            .unwrap();
        assert_eq!(
            out.status.code(),
            Some(42),
            "{label} {opt}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert_eq!(String::from_utf8_lossy(&out.stdout), trace);
    }
    fs::remove_dir_all(dir).unwrap();
}
#[test]
fn records_enums_and_iteration() {
    native("pixels", include_str!("../../../examples/modern.dx"), "");
    native(
        "scopes",
        r#"
    import std::core;
    struct Size {w:usize,h:usize}
    fn shape(w:usize)->Size{.{h:2,w}}
    fn area(s:Size)->usize{s.w*s.h}
    fn f(x:bool)->core::Result<u8,i32>{if x {return core::Result::Ok(42);}; core::Result::Err(-1)}
    fn noop(enabled:bool){if enabled {return;};assert(false)}
    fn main()->i32{
        let a:core::Option<u8>=core::Option::None();
        if let core::Option::Some(x)=a {return i32(x);}
        let core::Result::Err(e)=f(false) else {return 0;};
        let core::Result::Ok(y)=f(true) else {return 0;};
        noop(e<0);
        let h:usize=2;
        assert(area(.{w:21,h})==area(shape(21)));
        match f(true){core::Result::Ok(n)=>i32(n),core::Result::Err(_)=>0}
    }"#,
        "",
    );
}
#[test]
fn is_borrows_places_and_evaluates_once() {
    native(
        "is-places",
        r#"
        import std::memory as mem;
        struct R { n:i32 }
        impl Drop for R { fn drop(self) { trace(self.n) } }
        enum Event { Idle, Text(R), Quit, Wait, Click(i32) }
        #[immovable]
        struct Envelope { event:Event }
        fn make(n:i32)->Event { trace(n); Event::Text(R(n+1)) }
        fn index()->usize { trace(6); 0 }
        fn peek(value:&mut Event)->bool {
            assert(value is Event::Text(_));
            assert(*value is (Event::Quit | Event::Text(_)));
            !(value is Event::Idle)
        }
        fn main()->i32 {
            let mut event=make(1);
            assert(event is Event::Text(_) && peek(&mut event));
            assert(!(event is (Event::Wait | Event::Idle | Event::Click(_))));
            assert(event is Event::Text(_) || make(90) is Event::Idle);
            assert(make(3) is (Event::Click(_) | Event::Idle | Event::Text(_)));
            trace(5);
            assert(Event::Click(9) is (Event::Idle | Event::Click(_)));
            assert(Event::Idle() is (Event::Idle | Event::Quit));
            let mut queue=mem::Vec::<Event>::new();
            queue.push(Event::Text(R(7)));
            assert(queue[index()] is (Event::Idle | Event::Text(_)));
            let envelope=Envelope(Event::Text(R(8)));
            assert(envelope.event is Event::Text(_));
            assert(!(envelope.event is Event::Quit));
            let Event::Text(item)=event else { return 0; };
            40+item.n
        }"#,
        "1\n3\n4\n5\n6\n2\n8\n7\n",
    );
}

#[test]
fn is_supports_generic_borrows_and_nullable_pointer_fields() {
    native(
        "is-niche",
        r#"
        import std::core as c;
        import std::ffi;
        struct Slot { n:i32, ptr:c::Option<*const i32> }
        fn some<T>(x:&c::Option<T>)->bool { x is c::Option::Some(_) }
        fn main()->i32 {
            let n=42;
            let a=Slot(1,c::Option::Some(ffi::as_ptr(&n)));
            let b=Slot(2,c::Option::None());
            assert(a.ptr is c::Option::Some(_));
            assert(b.ptr is c::Option::None);
            assert(some(&a.ptr) && !some(&b.ptr));
            let c::Option::Some(p)=a.ptr else {return 0;};
            *p
        }"#,
        "",
    );
}

#[test]
fn is_participates_in_borrow_diagnostics() {
    let src = r#"
        enum E { A, B }
        fn main()->i32 {
            let mut e=E::A();
            let exclusive=&mut e;
            assert(e is E::A);
            if exclusive is E::B { 0 } else { 42 }
        }
    "#;
    let warnings =
        deox_compiler::check_borrows(src, "is.dx", &mut deox_compiler::Timer::new(false), false)
            .unwrap();
    assert!(warnings.contains("W0304"), "{warnings}");
}

#[test]
fn is_diagnostics() {
    for (expr, expected) in [
        ("v is E::B(n)", "cannot bind variables"),
        ("v is (E::A | E::B(ref x))", "cannot bind variables"),
        ("v is E::B(ref _)", "cannot bind variables"),
        ("v is E::B", "invalid variant pattern"),
        ("v is E::A(_)", "invalid variant pattern"),
        ("v is E::A | E::B(_)", "parentheses"),
        ("v is (E::A | E::A)", "duplicate"),
        ("v is (E::A | F::A)", "wrong enum"),
        ("v is E::Other", "unknown variant"),
        ("v is A", "qualify patterns"),
        ("v is _", "Enum::Variant"),
        ("v is ()", "expected an enum pattern"),
        ("v is (E::A |)", "expected an enum pattern"),
        ("v is (E::A || E::B(_))", "single '|'"),
        ("42 is E::A", "requires an enum"),
        ("v is E::A == true", "chained equality"),
        ("1 == 2 is E::A", "chained equality"),
        ("v is E::A is E::A", "chained equality"),
        ("v; v is E::A", "E0201"),
    ] {
        let src = format!(
            "enum E{{A,B(i32)}} enum F{{A}} fn main()->i32{{let v=E::A();let x={expr};42}}"
        );
        let error =
            deox_compiler::compile(&src, "is.dx", false, &mut deox_compiler::Timer::new(false))
                .unwrap_err();
        assert!(error.contains(expected), "{expr}: {error}");
    }
}

#[test]
fn range_boundaries_and_loop_control() {
    native(
        "ranges",
        r#"
    fn limit()->usize {trace(9);4}
    fn main()->i32{
        let mut sum=0;
        for i in 0..limit(){
            if i==0{continue;}
            for j in 1..=4 { if j>2{break;};sum+=i32(i)*j; }
        }
        assert(sum==18);
        for n in 255u8..=255u8 {sum+=1;}
        for n in 2147483647..=2147483647 {sum+=1;continue;}
        for k in 5..2 {return 0;}
        let mut a:[u8;3]=[5,6,8];
        for x in &mut a {*x+=1;}
        let mut slice=&mut a[0..=2];
        for x in &mut slice {*x+=1;}
        for (i,x) in (&slice).enumerate(){sum+=i32(*x)-i32(i);}
        sum
    }"#,
        "9\n",
    );
}
#[test]
fn operators_and_context() {
    native(
        "ops",
        r#"
    fn fail()->bool{trace(0);false}
    fn id<T>(x:T)->T{x}
    fn both(a:bool,b:bool)->bool{a&&b}
    fn main()->i32{
        let lo=1;
        let hi=3;
        assert(both(lo<hi,hi>(lo)));
        assert(id::<usize>(42)==42usize);
        let b:u8=0xff;
        let m:u64=0xffff_ffff_ffff_ffffu64;
        assert(m>>63==1 && (b&0b1111)==0o17);
        assert(~0u8==b && -9/2==-4 && -9%2==-1);
        assert(2>=2 && 3>1 && 0!=1 && !false);
        assert(1+2*3<<1==14);
        assert(true||fail());
        assert(!(false&&fail()));
        let mut n:usize=1_024;
        n>>=3;
        n<<=1;
        n/=4;
        n%=50;
        n|=1;
        n^=3;
        n&=15;
        n*=4;
        n-=6;
        assert(n==42);
        comptime {assert((3<<4)/2==24); assert((~0u8&7)==7)}
        i32(id::<usize>(n))
    }"#,
        "",
    );
}
#[test]
fn destructors_and_frozen_places() {
    native(
        "drop",
        r#"
    import std::core; import std::memory as mem;
    struct R { n:i32 }
    impl Drop for R { fn drop(self){trace(self.n)} }
    struct Owner { value:R }
    fn index()->usize{trace(4);0}
    fn main()->i32 {
        let mut a=Owner(R(1));
        a.value=R(2);
        let mut v=mem::Vec::<R>::new();
        v.push(R(3));
        v.push(R(5));
        v.push(R(6));
        v[index()].n += 1;
        for r in v { trace(10+r.n); break; }
        let z:core::Option<R>=core::Option::Some(R(7));
        if let core::Option::Some(x)=z {trace(10+x.n)}
        let mut data=[40,0];
        data[index()]+=if true{data[0]=1;2}else{0};
        data[0]
    }"#,
        "1\n4\n14\n4\n5\n6\n17\n7\n4\n2\n",
    );
}
#[test]
fn receivers_and_explicit_trailing() {
    native(
        "receivers",
        r#"
    import std::memory as mem;
    #[immovable]
    struct R { x:i32 }
    trait Read {fn read(&self)->i32;}
    impl Read for R {fn read(&self)->i32{self.x}}
    impl R {
        fn bump(&mut self){self.x+=1;}
        #[trailing]
        fn visit(&self,f:impl Fn(i32)){f(self.x)}
    }
    fn main()->i32{
        let mut v=mem::Vec::<mem::Box<R>>::new_in(mem::allocator());
        v.push(mem::Box::<R>::init_in(mem::allocator()) [] || { R {x:40} });
        let r=v[0].get_mut();
        r.bump();
        r.bump();
        r.visit() [] |x| { assert(x==42)}
        let mut s=mem::String::new();
        s.push_str("abc");
        assert(s.len()==3);
        v[0].get().read()
    }"#,
        "",
    );
}
#[test]
fn diagnostics() {
    for src in [
        "fn id<T>(x:T)->T{x} fn main()->i32{id<i32>(42)}",
        "import std::memory as mem; fn main()->i32{let v=mem::Vec<i32>.new();0}",
    ] {
        assert!(
            deox_compiler::compile(
                src,
                "modern.dx",
                false,
                &mut deox_compiler::Timer::new(false)
            )
            .is_err()
        );
    }
    for (src, code) in [
        ("fn main()->i32{let x:u8=256;0}", "E0003"),
        ("fn main()->i32{let n=2u24;0}", "E0003"),
        ("fn main()->i32{let n=65536u16;0}", "E0003"),
        ("fn main()->i32{let n=-129i8;0}", "E0003"),
        ("fn main()->i32{let n=32768i16;0}", "E0003"),
        ("fn main()->i32{let n:usize=1u8;0}", "E0109"),
        (
            "import std::core;fn main()->i32{let x=core::Option::None();0}",
            "E0401",
        ),
        (
            "import std::memory as mem; fn main()->i32{let v=mem::vec::<i32>();v.push(1);0}",
            "E0301",
        ),
        (
            "import std::core;fn main()->i32{let x:core::Option<i32>=core::Option::Some(1);let core::Option::Some(k)=x else{0};k}",
            "E0501",
        ),
        ("fn run(){}fn main()->i32{run(){1};0}", "E0801"),
        (
            "struct X{n:i32}fn main()->i32{let a=X(1);a.n+=1;0}",
            "E0301",
        ),
        ("fn main()->i32{for x in 1..true{};0}", "E0205"),
        ("fn main()->i32{let mut n=true;n+=1;0}", "E0109"),
    ] {
        let e = deox_compiler::compile(
            src,
            "modern.dx",
            false,
            &mut deox_compiler::Timer::new(false),
        )
        .unwrap_err();
        assert!(e.contains(code), "{e}");
    }
}
#[test]
fn invalid_integer_operations_trap() {
    let dir = std::env::temp_dir().join(format!("dx-trap-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    for expr in ["1/0", "7%0", "-2147483648/-1", "1<<32", "8>>-1"] {
        fs::write(dir.join("main.dx"), format!("fn main()->i32{{{expr}}}")).unwrap();
        for level in ["-O0", "-O2"] {
            assert!(
                Command::new(env!("CARGO_BIN_EXE_deox"))
                    .current_dir(&dir)
                    .args(["build", "main.dx", level, "-o", "app"])
                    .status()
                    .unwrap()
                    .success()
            );
            assert_eq!(
                Command::new(dir.join("app"))
                    .current_dir(&dir)
                    .status()
                    .unwrap()
                    .signal(),
                Some(if cfg!(target_arch = "aarch64") { 5 } else { 4 }),
                "{expr} {level}"
            );
        }
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn closure_factories_and_specialization() {
    let example = include_str!("../../../examples/closures.dx");
    native("closures", example, "");
    let ir = deox_compiler::compile(
        example,
        "closures.dx",
        false,
        &mut deox_compiler::Timer::new(false),
    )
    .unwrap();
    assert!(ir.contains("call i32 @closure.") && !ir.contains("malloc"));
    native(
        "closure-generics",
        r#"
        fn transform<T,U>(x:T,f:impl Fn(T)->U)->U { f(x) }
        fn pass(f:impl Fn()->i32)->impl Fn()->i32 {f}
        fn wrapper(x:i32)->impl Fn()->i32{make(x)}
        fn twice(f:impl Fn(i32)->i32, n:i32)->i32 {f(f(n))}
        fn forward(g:impl Fn(i32)->i32)->i32 { twice(g,20) }
        fn main()->i32 {
            let z=[] || { 3 };
            let plus=[] |x:i32, y:i32| -> i32 { return x+y; };
            assert(plus(z(),4)==7);
            assert(make(1u8)()==1u8);
            assert(pass(wrapper(42))()==42);
            assert(transform(42,[] |x| {x==42}));
            assert(transform::<i32,u8>(42,[] |x| {u8(x)})==42u8);
            assert(forward([] |x| {x+11})==42);
            let a=offset(2);
            let b=[move a] |n:i32| {a(n)};
            b(40)
        }
        fn make<T:Copy>(n:T)->impl Fn()->T{[n] || {n}}
        fn offset(n:i32)->impl Fn(i32)->i32{return [n] |x| {n+x};}
    "#,
        "",
    );
}

#[test]
fn closure_borrows_and_drop() {
    native(
        "closure-borrow",
        r#"
        fn sum(f:impl FnMut(i32)->i32)->i32{f(11)+f(10)}
        fn main()->i32 {
            let n=3;
            let mut acc=0;
            let mut g=[&n,&mut acc] |i:i32| {acc+=i;acc+n};
            assert(g(2)==5);
            let result=sum(g);
            assert(acc==23);
            result
        }
    "#,
        "",
    );
    native(
        "closure-drop",
        r#"
        import std::memory as mem;
        struct R{n:i32}
        impl Drop for R{fn drop(self){trace(self.n)}}
        fn make(r:R)->impl Fn()->i32{[move r] || {r.n}}
        fn singleton<T:Move>(x:T)->mem::Vec<T>{
            let mut v=mem::Vec::<T>::new();
            v.push(x);
            v
        }
        fn main()->i32{
            let mut v=singleton(make(R(20)));
            v.push(make(R(22)));
            assert(v[0]()==20);
            v[0]()+v[1]()
        }
    "#,
        "22\n20\n",
    );
}

#[test]
fn closure_diagnostics() {
    for (src, code) in [
        ("fn main()->i32{let x=42;let f=[] || {x};f()}", "E0102"),
        ("fn main()->i32{let x=42;let f=[x,x] || {x};f()}", "E0803"),
        ("fn main()->i32{let x=42;let f=[x] || {x=1;x};f()}", "E0803"),
        ("fn main()->i32{let x=42;let f=[&mut x] || {x};0}", "E0301"),
        ("fn main()->i32{let x=42;let f=[mut x] || {x};f()}", "E0301"),
        ("fn main()->i32{let f=[] |n| {n};f(1)}", "E0803"),
        ("fn main()->i32{let f=[] || {42};f(1)}", "E0803"),
        ("fn main()->i32{let f=[] |x:i32| {x};f(false)}", "E0803"),
        ("fn main()->i32{let f=[] || {42};let g=f;f()}", "E0201"),
        (
            "fn bad()->impl Fn()->i32{let n=42;[&n] || {n}} fn main()->i32{0}",
            "E0803",
        ),
        (
            "fn run(f:impl Fn()->i32)->i32{f()} fn main()->i32{run([] || {true})}",
            "E0803",
        ),
        (
            "struct R{n:i32} fn main()->i32{let r=R(1);let f=[r] || {r.n};f()}",
            "E0803",
        ),
        (
            "struct R{n:i32} fn main()->i32{let r=R(1);let f=[move r] || {r.n};r.n}",
            "E0201",
        ),
        (
            "struct R{n:i32} fn main()->i32{let r=R(1);let f=[move r] || {r};0}",
            "E0803",
        ),
    ] {
        let err = deox_compiler::compile(
            src,
            "closures.dx",
            false,
            &mut deox_compiler::Timer::new(false),
        )
        .unwrap_err();
        assert!(err.contains(code), "{src}\n{err}");
    }
}

#[test]
fn trailing_capture_lifetime_and_array_arguments() {
    native(
        "trailing-captures",
        r#"
        import std::memory as mem;
        struct Owner { n:i32 }
        impl Drop for Owner {fn drop(self){trace(self.n)}}
        #[trailing]
        fn apply(f:impl Fn([i32;2])->i32)->i32 { f([40,2]) }
        fn main()->i32 {
            let r=Owner(7);
            let failed=mem::try_box_init_in(mem::limited_allocator(1)) [move r] || {
                trace(99);
                r.n
            };
            trace(8);
            apply() [] |a:[i32;2]| {a[0]+a[1]}
        }
    "#,
        "7\n8\n",
    );
}

#[test]
fn collections_match_rust_under_churn() {
    use std::collections::{HashMap, HashSet, VecDeque};
    use std::fmt::Write;
    let (mut counts, mut seen, mut queue) = (HashMap::new(), HashSet::new(), VecDeque::new());
    let mut expected = String::new();
    let mut seed = 17;
    for i in 0..4096 {
        seed = (seed * 251 + 1) % 65521;
        let key = seed % 197;
        let value = match seed % 4 {
            0 => {
                assert_eq!(seen.remove(&key), counts.contains_key(&key));
                queue.push_front(i);
                counts.remove(&key)
            }
            1 => {
                assert_eq!(seen.contains(&key), counts.contains_key(&key));
                queue.pop_front()
            }
            2 => {
                queue.push_back(key);
                counts.get(&key).copied()
            }
            _ => {
                assert_eq!(seen.insert(key), !counts.contains_key(&key));
                counts.insert(key, i).or_else(|| queue.pop_back())
            }
        };
        writeln!(expected, "{}", value.unwrap_or(-1)).unwrap();
    }
    native(
        "collections-churn",
        r#"
        import std::collections as c;
        import std::core;
        fn main()->i32 {
            let mut counts=c::HashMap::<i32,i32>::new();
            let mut seen=c::HashSet::<i32>::new();
            let mut queue=c::VecDeque::<i32>::new();
            let mut seed=17;
            for i in 0..4096 {
                seed=(seed*251+1)%65521;
                let key=seed%197;
                let op=seed%4;
                if op==0 {
                    assert(seen.remove(&key)==counts.contains_key(&key));
                    queue.push_front(i);
                    trace(core::unwrap_or(counts.remove(&key),-1))
                }
                if op==1 {
                    assert(seen.contains(&key)==counts.contains_key(&key));
                    trace(core::unwrap_or(queue.pop_front(),-1))
                }
                if op==2 {
                    queue.push_back(key);
                    trace(match counts.get(&key) { core::Option::None=>-1, core::Option::Some(v)=>*v })
                }
                if op==3 {
                    assert(seen.insert(key)==!counts.contains_key(&key));
                    trace(match counts.insert(key,i) {
                        core::Option::None=>core::unwrap_or(queue.pop_back(),-1), core::Option::Some(v)=>v
                    })
                }
                assert(counts.len()==seen.len())
            }
            42
        }
    "#,
        &expected,
    );
}
