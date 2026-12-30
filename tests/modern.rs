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
    native("pixels", include_str!("../examples/modern.dx"), "");
    native(
        "scopes",
        r#"
    mod core;
    struct Size {w:usize,h:usize}
    fn shape(w:usize)->Size{.{h:2,w}}
    fn area(s:Size)->usize{s.w*s.h}
    fn f(x:bool)->Result<u8,i32>{if x {return .Ok(42)}; .Err(-1)}
    fn noop(enabled:bool){if enabled {return};assert(false)}
    fn main()->i32{
        let a:Option<u8>=.None
        if let .Some(x)=a {return i32(x)}
        let .Err(e)=f(false) else {return 0}
        let .Ok(y)=f(true) else {return 0}
        noop(e<0)
        let h:usize=2
        assert(area(.{w:21,h})==area(shape(21)))
        match f(true){.Ok(n)=>i32(n),.Err(_)=>0}
    }"#,
        "",
    );
}
#[test]
fn range_boundaries_and_loop_control() {
    native(
        "ranges",
        r#"
    fn limit()->usize {trace(9);4}
    fn main()->i32{
        let mut sum=0
        for i in 0..limit(){
            if i==0{continue}
            for j in 1..=4 { if j>2{break};sum+=i32(i)*j }
        }
        assert(sum==18)
        for n in 255u8..=255u8 {sum+=1}
        for n in 2147483647..=2147483647 {sum+=1;continue}
        for k in 5..2 {return 0}
        let mut a:[u8;3]=[5,6,8]
        for x in &mut a {*x+=1}
        let mut slice=&mut a[0..=2]
        for x in &mut slice {*x+=1}
        for (i,x) in (&slice).enumerate(){sum+=i32(*x)-i32(i)}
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
        let lo=1
        let hi=3
        assert(both(lo<hi,hi>(lo)))
        assert(id::<usize>(42)==42usize)
        let b:u8=0xff
        let m:u64=0xffff_ffff_ffff_ffffu64
        assert(m>>63==1 && (b&0b1111)==0o17)
        assert(~0u8==b && -9/2==-4 && -9%2==-1)
        assert(2>=2 && 3>1 && 0!=1 && !false)
        assert(1+2*3<<1==14)
        assert(true||fail())
        assert(!(false&&fail()))
        let mut n:usize=1_024
        n>>=3
        n<<=1
        n/=4
        n%=50
        n|=1
        n^=3
        n&=15
        n*=4
        n-=6
        assert(n==42)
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
    mod memory;
    struct R { n:i32 }
    impl Drop for R { fn drop(self){trace(self.n)} }
    struct Owner { value:R }
    fn index()->usize{trace(4);0}
    fn main()->i32 {
        let mut a=Owner(R(1))
        a.value=R(2)
        let mut v=Vec::<R>.new()
        v.push(R(3))
        v.push(R(5))
        v.push(R(6))
        v[index()].n += 1
        for r in v { trace(10+r.n); break }
        let z:Option<R>=.Some(R(7))
        if let .Some(x)=z {trace(10+x.n)}
        let mut data=[40,0]
        data[index()]+=if true{data[0]=1;2}else{0}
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
    mod memory;
    #[immovable]
    struct R { x:i32 }
    trait Read {fn read(&self)->i32}
    impl Read for R {fn read(&self)->i32{self.x}}
    impl R {
        fn bump(&mut self){self.x+=1}
        #[trailing]
        fn visit(&self,f:fn(i32)){f(self.x)}
    }
    fn main()->i32{
        let mut v=Vec::<Box<R>>.new_in(allocator())
        v.push(Box::<R>.init_in(allocator()){ R {x:40} })
        let r=v[0].get_mut()
        r.bump()
        r.bump()
        r.visit {x -> assert(x==42)}
        let mut s=String.new()
        s.push_str("abc")
        assert(s.len()==3)
        v[0].get().read()
    }"#,
        "",
    );
}
#[test]
fn diagnostics() {
    for src in [
        "fn id<T>(x:T)->T{x} fn main()->i32{id<i32>(42)}",
        "mod memory; fn main()->i32{let v=Vec<i32>.new();0}",
    ] {
        assert!(deox::compile(src, "modern.dx", false, &mut deox::Timer::new(false)).is_err());
    }
    for (src, code) in [
        ("fn main()->i32{let x:u8=256;0}", "E0003"),
        ("fn main()->i32{let n=2u16;0}", "E0003"),
        ("fn main()->i32{let n:usize=1u8;0}", "E0109"),
        ("fn main()->i32{let x=.None;0}", "E0401"),
        (
            "mod memory; fn main()->i32{let v=vec::<i32>();v.push(1);0}",
            "E0301",
        ),
        (
            "mod core;fn main()->i32{let x:Option<i32>=.Some(1);let .Some(k)=x else{0};k}",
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
        let e = deox::compile(src, "modern.dx", false, &mut deox::Timer::new(false)).unwrap_err();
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
                Some(4),
                "{expr} {level}"
            );
        }
    }
    fs::remove_dir_all(dir).unwrap();
}
