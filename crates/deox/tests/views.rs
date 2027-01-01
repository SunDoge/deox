use deox_compiler::{Timer, check_source, compile};
use std::{fs, os::unix::process::ExitStatusExt, process::Command};
const IMAGE: &str = include_str!("../../../examples/image.dx");
fn native(label: &str, src: &str, trap: bool) {
    let dir = std::env::temp_dir().join(format!("deox-view-{label}-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let input = dir.join("input.dx");
    let exe = dir.join("image");
    fs::write(&input, src).unwrap();
    for opt in ["-O0", "-O2"] {
        assert!(
            Command::new(env!("CARGO_BIN_EXE_deox"))
                .arg("build")
                .arg(&input)
                .args([opt, "-o"])
                .arg(&exe)
                .status()
                .unwrap()
                .success(),
            "{label}"
        );
        let status = Command::new(&exe).current_dir(&dir).status().unwrap();
        if trap {
            assert_eq!(
                status.signal(),
                Some(if cfg!(target_arch = "aarch64") { 5 } else { 4 }),
                "{label} {opt}"
            )
        } else {
            assert_eq!(status.code(), Some(42))
        }
    }
    fs::remove_dir_all(dir).unwrap()
}
#[test]
fn optional_values_require_explicit_handling_without_ffi() {
    let src = r#"
        import std::core;
        fn next(count:core::Option<&i32>) -> core::Option<i32> {
            let n = count?;
            core::Option::Some(*n + 1)
        }
        fn main() -> i32 {
            let n = 41;
            let none:core::Option<&i32> = core::Option::None();
            assert(core::unwrap_or(next(none), 0) == 0);
            let empty:core::Option<&[u8]> = core::Option::Some("");
            let core::Option::Some(bytes) = empty else {return 1;};
            assert(bytes.len() == 0);
            core::unwrap_or(next(core::Option::Some(&n)), 0)
        }
    "#;
    native("option", src, false);
    for (body, hint) in [
        ("let x:i32=null;0", "values are non-null"),
        ("let x:core::Option<i32>=null;0", "core::Option::None()"),
        ("let x:&i32=0;0", "non-null reference"),
        ("let x:core::Option<i32>=42;0", "core::Option::Some"),
        (
            "let x:core::Option<i32>=core::Option::None();x",
            "Unwrap the Option",
        ),
        (
            "let x:core::Option<&i32>=core::Option::None();let r:&i32=x;0",
            "non-null reference",
        ),
        (
            "let x:core::Option<&i32>=core::Option::None();*x",
            "optional reference",
        ),
        (
            "let x:core::Option<&mut i32>=core::Option::None();*x=42;0",
            "optional reference",
        ),
        (
            "let x:core::Option<&[i32]>=core::Option::None();x[0]",
            "before indexing",
        ),
    ] {
        let src = format!("import std::core;fn main()->i32{{{body}}}");
        let err = compile(&src, "option.dx", false, &mut Timer::new(false)).unwrap_err();
        assert!(err.contains(hint), "{body}: {err}");
    }
}

#[test]
fn padded_crop_and_ir() {
    let build = || compile(IMAGE, "image.dx", false, &mut Timer::new(false)).unwrap();
    let before = build();
    native("before", IMAGE, false);
    let warnings = check_source(IMAGE, "image.dx", &mut Timer::new(false), false).unwrap();
    assert!(warnings.is_empty(), "{warnings}");
    assert_eq!(before, build());
    native("after", IMAGE, false);
    assert!(
        before.contains("llvm.umul.with.overflow.i64")
            && before.contains("llvm.uadd.with.overflow.i64")
    );
    assert!(!before.contains("noalias"));
    for (label, replace) in [
        ("width", "crop(img, two, one, two, two)"),
        ("origin", "crop(img, usize(4), one, two, two)"),
        (
            "overflow",
            "crop(ImageView(img.pixels, img.width, img.height, usize(2147483647) * usize(2147483647) * usize(4)), one, one, two, two)",
        ),
    ] {
        native(
            label,
            &IMAGE.replace("crop(img, one, one, two, two)", replace),
            true,
        )
    }
}
#[test]
fn bounds_and_writes() {
    native(
        "mut",
        r#"fn main()->i32{
 let mut a=[10,20];
 let s=&mut a[0..2];
 s[0]=22;
 let mut b=s[1];
 let r=&mut b;
 *r=*r+s[0];
 b
}"#,
        false,
    );
    for (label, expr) in [
        ("empty", "a[0..0][0]"),
        ("past", "a[2]"),
        ("reverse", "a[1..0][0]"),
        ("big", "a[0..3][0]"),
        ("underflow", "i32(usize(0)-usize(1))"),
        (
            "mul",
            "i32(usize(10000000)*usize(10000000)*usize(10000000))",
        ),
    ] {
        native(
            label,
            &format!("fn main()->i32{{let a=[1,2];{expr}}}"),
            true,
        )
    }
}
#[test]
fn warnings_are_independent() {
    let file = std::env::temp_dir().join(format!("deox-check-{}.dx", std::process::id()));
    for (src, code) in [
        (
            "fn view()->&[i32]{let data=[1,2]; &data[0..2]} fn main()->i32{0}",
            "W0301",
        ),
        ("fn main()->i32{let p=&(1+1); 0}", "W0302"),
        (
            "struct R{x:i32} fn main()->i32{let a=R(1);let v=&a.x;let b=a;*v}",
            "W0303",
        ),
        (
            "fn main()->i32{let p=if true {let a=1;&a}else{return 0;}; *p}",
            "W0303",
        ),
    ] {
        fs::write(&file, src).unwrap();
        for strict in [false, true] {
            let mut c = Command::new(env!("CARGO_BIN_EXE_deox"));
            c.args(["check", "--all"]).arg(&file).env("PATH", "");
            if strict {
                c.arg("--strict");
            }
            let out = c.output().unwrap();
            let msg = String::from_utf8_lossy(&out.stderr);
            assert_eq!(out.status.success(), !strict, "{msg}");
            assert!(msg.contains(code), "{msg}")
        }
    }
    fs::remove_file(file).unwrap();
}

#[test]
fn view_origins_survive_calls_joins_and_loop_back_edges() {
    let src = r#"
        struct Frame { n:i32 }
        fn draw(f:&mut Frame) {f.n+=1;}
        fn branch(b:bool)->i32 {
            let mut frame=Frame(40);
            let current=&mut frame;
            draw(current);
            if b {draw(&mut frame)}
            draw(current);
            frame.n
        }
        fn repeat(n:i32)->i32 {
            let mut frame=Frame(40);
            let current=&mut frame;
            for i in 0..n {
                draw(current);
                draw(&mut frame)
            }
            frame.n
        }
        fn id(x:&i32)->&i32 {x}
        fn read(b:bool)->i32 {
            let a=Frame(1);
            let other=Frame(2);
            let p=if b {id(&a.n)} else {id(&other.n)};
            let moved=a;
            *p
        }
        fn main()->i32 {branch(false)+repeat(1)+read(false)}
    "#;
    let warnings =
        deox_compiler::check_borrows(src, "frame.dx", &mut Timer::new(false), false).unwrap();
    assert_eq!(warnings.matches("W0304").count(), 2, "{warnings}");
    assert_eq!(warnings.matches("W0303").count(), 1, "{warnings}");
}

#[test]
fn reject_mutability_and_reference_moves() {
    for body in [
        "let x=1; let a=&mut x",
        "let x=1;let a=&x;*a=2",
        "let a=[1];a[0]=2",
        "let x=R(1);let a=&x;let b=*a",
        "let mut v=1;let a=&mut v;let b=a;*a=2",
    ] {
        let s = format!("struct R{{x:i32}} fn main()->i32{{{body};0}}");
        assert!(
            compile(&s, "bad", false, &mut Timer::new(false)).is_err(),
            "{s}"
        );
        assert!(
            check_source(&s, "bad", &mut Timer::new(false), false).is_err(),
            "{s}"
        )
    }
}
#[test]
fn borrowed_method_and_inline_storage() {
    let src = r#"
 struct Buffer { values:[i32;2] }
 impl Buffer {fn view(&self)->&[i32] { &self.values[0..2] }}
 fn main()->i32 {
    let mut buf=Buffer([20,21]);
    let v=(&buf).view();
    buf.values[1]=22;
    v[0]+v[1]
 }
 "#;
    let warnings = check_source(src, "buf.dx", &mut Timer::new(false), false).unwrap();
    assert!(warnings.is_empty(), "{warnings}");
    native("inline", src, false);
}
#[test]
fn freeze_pointer_and_project_writable_views() {
    native(
        "freeze",
        r#"
 fn main()->i32{
 let mut a=0;
 let mut b=0;
 let mut p=&mut a;
 *p=if true {p=&mut b;42} else {0};
 a
 }
 "#,
        false,
    );
    native(
        "writable",
        r#"
 struct View{pixels:&mut [i32]}
 fn main()->i32{
 let mut a=[0,0];
 let view=View(&mut a[0..2]);
 view.pixels[1]=40;
 let r=&mut view.pixels[1];
 let s=&mut *r;
 *s=*r+2;
 a[1]
 }
 "#,
        false,
    );
    native(
        "nested-field",
        r#"
 struct P{x:i32}
 struct Q{p:&P}
 fn main()->i32{let p=P(42);let q=Q(&p);q.p.x}
 "#,
        false,
    )
}

#[test]
fn mutable_reference_arguments_reborrow_only_for_reference_parameters() {
    let src = r#"
        struct Frame { count:i32 }
        struct Add { n:i32 }
        impl Add {
            fn show(self, frame:&mut Frame) {frame.count+=self.n;}
        }
        trait Draw { fn draw(self, frame:&mut Frame); }
        impl Draw for Add {
            fn draw(self, frame:&mut Frame) {self.show(frame)}
        }
        fn add(frame:&mut Frame, n:i32) {frame.count+=n;}
        fn forward<T>(target:&mut T, f:impl Fn(&mut T)) {
            f(target);
            f(target)
        }
        fn build(frame:&mut Frame) {
            add(frame,1);
            Add(2).show(frame);
            Add(3).draw(frame);
            Draw::draw(Add(4),frame);
            forward(frame,[] |f| {add(f,10)});
            for i in 0..3 {Add(4).show(frame)}
            assert(frame.count==42)
        }
        fn main()->i32 {let mut frame=Frame(0);build(&mut frame);frame.count}
    "#;
    native("reborrow-argument", src, false);
    let warnings =
        deox_compiler::check_borrows(src, "frame.dx", &mut Timer::new(false), false).unwrap();
    assert!(warnings.is_empty(), "{warnings}");

    for body in [
        "take(r)",
        "take::<&mut i32>(r)",
        "let other=r",
        "let stored=Holder(r)",
    ] {
        let code = format!(
            "struct Holder {{r:&mut i32}} fn take<T>(value:T){{}}
             fn main()->i32 {{let mut x=0; let r=&mut x; {body}; *r=42; x}}"
        );
        let err = compile(&code, "moves.dx", false, &mut Timer::new(false)).unwrap_err();
        assert!(err.contains("E0201"), "{body}: {err}");
    }
    for arg in ["x", "&x"] {
        let code =
            format!("fn add(r:&mut i32){{*r=42;}} fn main()->i32 {{let mut x=0; add({arg}); x}}");
        assert!(compile(&code, "borrow.dx", false, &mut Timer::new(false)).is_err());
    }
}
