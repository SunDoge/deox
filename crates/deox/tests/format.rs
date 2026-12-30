use deox_compiler::{Sources, Timer};
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};

const DX: &str = env!("CARGO_BIN_EXE_deox");
fn dir(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("deox-fmt-{tag}-{}", std::process::id()));
    fs::create_dir_all(&d).unwrap();
    d
}
fn run(root: &Path, cmd: &str, args: &[&str]) -> (Vec<u8>, Vec<u8>) {
    let result = Command::new(cmd)
        .args(args)
        .current_dir(root)
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{cmd} {args:?} {:?} {}",
        result.status,
        String::from_utf8_lossy(&result.stderr)
    );
    (result.stdout, result.stderr)
}

#[test]
fn streams_allocators_and_evaluation_order() {
    let root = dir("streams");
    let big = "测".repeat(400);
    let source=r#"
        import std::io as terminal;
        import std::fmt;
        import std::log;
        import std::memory as mem;
        fn display<T:Number>(x:T){terminal::print("{} ",x)}
        fn step(x:&mut i32)->i32 { *x += 1; *x }
        fn main()->i32{
            terminal::println("{{example}} %s %n\0 中文");
            terminal::println();
            let mut n=0;
            display(step(&mut n));
            terminal::print("{} ",step(&mut n));
            terminal::println("{:X} {:x} {:b} {:o} {} {}", 0xffffffffu32,-42,5u8,8usize, true, false);
            let label=mem::string("Count");
            let mut title=fmt::format_in(mem::limited_allocator(256), "{}: {}",label,n);
            assert(title.allocator().limit==256);
            fmt::write(&mut title, " FPS {:.2}", 59.875f32);
            terminal::println("{} / {} / {} / {}",title,&title,label,fmt::format("{}", -9223372036854775808i64));
            fmt::write(&mut title, " copy of {}", title.as_bytes());
            terminal::println("{}",title);
            terminal::println("before{}after", "BIG");
            terminal::eprint("test");
            terminal::eprintln(" {}","err");
            log::debug("step {}",step(&mut n));
            log::info("{}",n);
            log::warn("{}",18446744073709551615u64);
            log::error("boom");
            0
        }
    "#.replace("BIG",&big);
    fs::write(root.join("app.dx"), source).unwrap();
    for (profile, flags) in [
        ("debug", "-O0"),
        ("release", "-O2"),
        ("debug", "--sanitize=all"),
    ] {
        run(
            &root,
            DX,
            &["build", "app.dx", "--profile", profile, flags, "-o", "app"],
        );
        let (out, err) = run(&root, "./app", &[]);
        let title = "Count: 2 FPS 59.88";
        assert_eq!(
            String::from_utf8(out).unwrap(),
            format!(
                "{{example}} %s %n\0 中文\n\n1 2 FFFFFFFF -2a 101 10 true false\n{title} / {title} / Count / -9223372036854775808\n{title} copy of {title}\nbefore{big}after\n"
            )
        );
        let info = if profile == "debug" {
            "[DEBUG] step 3\n[INFO] 3"
        } else {
            "[INFO] 2"
        };
        assert_eq!(
            String::from_utf8(err).unwrap(),
            format!("test err\n{info}\n[WARN] 18446744073709551615\n[ERROR] boom\n")
        );
    }
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn format_diagnostics_and_pruning() {
    for (body, error) in [
        (r#"let s="Hi";io::println(s)"#, "literal format"),
        (r#"io::println("{")"#, "unclosed"),
        (r#"io::println("}")"#, "unmatched"),
        (r#"io::println("{:02}")"#, "E1301"),
        (r#"io::println("{:.19}",1.0)"#, "precision"),
        (r#"io::println("{}")"#, "missing format argument"),
        (r#"io::println("hello",5)"#, "unused format argument"),
        (r#"io::println("{:.2}",5)"#, "E1302"),
        (r#"io::println("{:x}",2.0)"#, "E1302"),
        (r#"io::println("{}",[1,2])"#, "E1302"),
    ] {
        let s = format!("import std::io; fn main()->i32{{{body};0}}");
        let msg = Sources::configured("test.dx", &s, true, false)
            .unwrap()
            .check(&mut Timer::new(false), false, false)
            .unwrap_err();
        assert!(msg.contains(error), "{body} {msg}");
    }
    let empty = r#"import std::io; fn main()->i32 {io::print("");io::eprint("");0}"#;
    let ir = Sources::configured("empty.dx", empty, true, false)
        .unwrap()
        .llvm_ir(&mut Timer::new(false), false)
        .unwrap();
    assert!(!ir.contains("@write("));
    let src = r#"import std::io;import std::log;
        fn slow()->i32 {io::println("expensive");42}
        fn main()->i32 {io::println("hello"); log::debug("{}",slow());0}"#;
    let ir = Sources::configured("test.dx", src, false, false)
        .unwrap()
        .llvm_ir(&mut Timer::new(false), false)
        .unwrap();
    for dead in [
        "@dx.alloc",
        "@calloc",
        "@malloc",
        "@realloc",
        "@printf",
        "@snprintf",
        "std$render$",
        "slow(",
        "[512 x i8]",
    ] {
        assert!(!ir.contains(dead), "{dead}");
    }
}

#[test]
fn fixed_floats_match_rust() {
    let root = dir("decimal");
    fs::write(
        root.join("test.dx"),
        r#"import std::io;
        #[export] fn number(x:f64){io::println("{:.0} {:.2} {:.8} {:.18}",x,x,x,x)}"#,
    )
    .unwrap();
    fs::write(root.join("test.rs"),r#"
        unsafe extern "C" {fn number(x:f64);}
        fn main(){
            let mut check=|v:f64| {
                unsafe {number(v);}
                eprintln!("{v:.0} {v:.2} {v:.8} {v:.18}");
            };
            for v in [0.0,-0.0,1.125,-1.135,0.5,9.995,9.999,99.5,1e-23, f64::MAX, f64::MIN_POSITIVE,
              f64::from_bits(1),f64::from_bits((1u64<<52)-1),f64::NAN, f64::INFINITY,f64::NEG_INFINITY]{check(v);}
            let mut bits=1234u64;
            for _ in 0..512 {
                bits=bits.wrapping_mul(6364136223846793005).wrapping_add(1);
                check(f64::from_bits(bits));
            }
        }"#).unwrap();
    for opt in ["-O0", "-O2"] {
        run(
            &root,
            DX,
            &["build", "test.dx", opt, "--emit=obj", "-o", "test.o"],
        );
        run(
            &root,
            "rustc",
            &[
                "--edition=2024",
                "test.rs",
                "-Clink-arg=test.o",
                "-o",
                "test",
            ],
        );
        let (out, err) = run(&root, "./test", &[]);
        let a = String::from_utf8(out).unwrap();
        let b = String::from_utf8(err).unwrap();
        assert_eq!(a.lines().count(), 528);
        for (i, (line, want)) in a.lines().zip(b.lines()).enumerate() {
            assert_eq!(line, want, "line {i}");
        }
    }
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn decimal_inputs_round_once_at_each_width() {
    let root = dir("parse");
    fs::write(
        root.join("parse.dx"),
        include_str!("../../../tests/decimal/parse.dx"),
    )
    .unwrap();
    fs::write(
        root.join("host.rs"),
        include_str!("../../../tests/decimal/host.rs"),
    )
    .unwrap();
    for opt in ["-O0", "-O2"] {
        run(
            &root,
            DX,
            &["build", "parse.dx", opt, "--emit=obj", "-o", "parse.o"],
        );
        run(
            &root,
            "rustc",
            &[
                "--edition=2024",
                "host.rs",
                "-Clink-arg=parse.o",
                "-o",
                "host",
            ],
        );
        run(&root, "./host", &[]);
    }
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn forwarding_composes_without_heap_or_repeated_argument_evaluation() {
    let root = dir("forward");
    let source = r#"
        import std::io;
        import std::log;
        fn step(x:&mut i32)->i32 { *x+=1; *x }
        fn main()->i32 {
            let mut n=0;
            label("A {{}} {} {}",step(&mut n),step(&mut n));
            note("tag {}",step(&mut n));
            label("plain");
            io::println("{}",n);
            0
        }
        #[format] fn label(text:&[u8]) { io::println("{{ {} }}",text) }
        #[format] fn note(text:&[u8]) { log::debug("[app] {}",text); }
    "#;
    fs::write(root.join("app.dx"), source).unwrap();
    for (profile, expected, err) in [("debug", 3, "[DEBUG] [app] tag 3\n"), ("release", 2, "")] {
        run(
            &root,
            DX,
            &["build", "app.dx", "--profile", profile, "-o", "app"],
        );
        let (out, log) = run(&root, "./app", &[]);
        assert_eq!(
            out,
            format!("{{ A {{}} 1 2 }}\n{{ plain }}\n{expected}\n").as_bytes()
        );
        assert_eq!(log, err.as_bytes());
        let ir = Sources::configured("app.dx", source, profile == "debug", false)
            .unwrap()
            .llvm_ir(&mut Timer::new(false), false)
            .unwrap();
        for dead in ["@malloc(", "@realloc(", "$note(", "$label(", "$println("] {
            assert!(!ir.contains(dead), "{dead}");
        }
    }
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn discarded_streams_prune_argument_dependencies_and_reject_bad_templates() {
    let source = r#"
        import std::log;
        fn bad()->i32 {undefined()}
        fn wrap(x:i32)->i32{x}
        fn kept()->i32{42}
        fn main()->i32{log::debug("{}",wrap(bad()));kept()}
    "#;
    for (debug, all) in [(true, false), (false, false), (false, true)] {
        let result = Sources::configured("app.dx", source, debug, all)
            .unwrap()
            .check(&mut Timer::new(false), false, false);
        if debug || all {
            assert!(result.unwrap_err().contains("E0102"));
        } else {
            result.unwrap();
        }
    }
    let bad = source.replace("{}", "{");
    assert!(
        Sources::configured("app.dx", &bad, false, false)
            .unwrap()
            .check(&mut Timer::new(false), false, false)
            .unwrap_err()
            .contains("E1301")
    );
    for signature in [
        "fn f(x:i32){}",
        "fn f(text:&[u8]) {io::println(\"{}{}\",text,text)}",
        "fn f(text:&[u8]) {io::println(\"{}\", 1)}",
        "fn f(text:&[u8]) {io::println(\"{:x}\",text)}",
        "fn f(text:&[u8]) {let x=1;io::println(\"{}\",text)}",
    ] {
        let source = format!("import std::io; #[format] {signature} fn main()->i32{{0}}");
        let msg = Sources::configured("app.dx", &source, true, false)
            .unwrap()
            .check(&mut Timer::new(false), false, false)
            .unwrap_err();
        assert!(msg.contains("E1303"), "{msg}");
    }
}
