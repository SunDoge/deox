use deox_compiler::{Sources, Timer};
use std::{fs, path::Path, process::Command};

fn ir(src: &str) -> String {
    Sources::load("test.dx", src)
        .unwrap()
        .llvm_ir(&mut Timer::new(false), false)
        .unwrap()
}

#[test]
fn is_reads_one_tag_and_combines_adjacent_variants() {
    let src = r#"
        enum Event { Idle, Key(i32), Click(i32), Redraw, Quit }
        fn active(e:&Event)->bool { e is (Event::Click(_) | Event::Quit | Event::Key(_)) }
        fn main()->i32 { if active(&Event::Click(1)) {42} else {0} }
    "#;
    let ir = ir(src);
    let body = ir
        .split_once("define internal i1 @active(")
        .unwrap()
        .1
        .split_once('}')
        .unwrap()
        .0;
    assert_eq!(body.matches("load i32").count(), 1, "{body}");
    assert_eq!(body.matches("icmp ").count(), 2, "{body}");
    assert!(
        !body.contains("br i1") && !body.contains("load %S"),
        "{body}"
    );
}

#[test]
fn simplify_only_proven_scalar_paths() {
    let code = ir(
        "fn unused()->i32{0} fn inc(x:i32)->i32{x+1} fn main()->i32{if 3<5{inc(41)}else{unused()}}",
    );
    assert!(code.contains("ret i32 42"));
    assert!(!code.contains("@inc") && !code.contains("@unused"));
    let dynamic =
        ir("extern fn getpid()->i32;fn double(x:i32)->i32{x+x}fn main()->i32{double(getpid())}");
    assert!(dynamic.contains("call i32 @getpid()") && dynamic.contains("call i32 @double"));
    assert!(!dynamic.contains("alloca"));
    let checked = ir("fn main()->i32{let x=usize(0);let y=x-1;42}");
    assert!(checked.contains("call {i64, i1} @llvm.usub.with.overflow.i64"));
    assert!(checked.contains("call void @llvm.trap()"));
    let recursive = ir("fn f()->i32{f()} fn main()->i32{f()}");
    assert!(recursive.contains("call i32 @f()"));
}

fn build(root: &Path, flags: &[&str], code: i32) -> String {
    let out = root.join("app");
    let result = Command::new(env!("CARGO_BIN_EXE_deox"))
        .env_remove("LD_LIBRARY_PATH")
        .arg("build")
        .arg(root.join("app.dx"))
        .args(["--timings", "--cache-dir"])
        .arg(root.join("cache"))
        .args(flags)
        .arg("-o")
        .arg(&out)
        .output()
        .unwrap();
    let log = String::from_utf8(result.stderr).unwrap();
    assert!(result.status.success(), "{log}");
    assert_eq!(
        Command::new(out).status().unwrap().code(),
        Some(code),
        "{log}"
    );
    log
}

#[test]
fn known_divisors_and_shifts_remove_only_proven_guards() {
    let guards = |expr: &str| {
        let code = ir(&format!(
            "extern fn getpid()->i32; fn main()->i32{{let n=getpid();{expr}}}"
        ));
        code.matches("call void @llvm.trap()").count()
    };
    for expr in ["n/8", "n%65521", "n<<0", "n>>31"] {
        assert_eq!(guards(expr), 0, "{expr}");
    }
    for expr in ["n/0", "n%0", "n/(-1)", "n%(-1)", "n<<32", "n>>(-1)", "n<<n"] {
        assert!(guards(expr) > 0, "{expr}");
    }
    assert_eq!(guards("n/getpid()"), 2);
}

#[test]
fn optimized_units_recover_one_corrupt_object_and_reuse_other_groups() {
    let root = std::env::temp_dir().join(format!("deox-opt-units-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    let mut src = String::from("extern fn getpid()->i32;\n");
    for i in 0..120 {
        src += &format!("fn leaf_{i}(x:i32)->i32{{x+1}}\n");
    }
    src += "fn main()->i32{let p=getpid();let mut n=p;\n";
    for i in 0..120 {
        src += &format!("n=leaf_{i}(n);\n");
    }
    src += "n-p-78}";
    let input = root.join("app.dx");
    fs::write(&input, &src).unwrap();
    let flags = ["-O2", "--codegen-units", "8"];
    let first = build(&root, &flags, 42);
    assert!(first.contains("optimized units: 0 reused,"), "{first}");
    assert!(!first.contains("0 reused, 1 compiled"), "{first}");
    assert!(build(&root, &flags, 42).contains("source + object cache hit"));
    let damaged = fs::read_dir(root.join("cache"))
        .unwrap()
        .map(|e| e.unwrap().path())
        .find(|p| p.extension().is_some_and(|s| s == "dxo"))
        .unwrap();
    fs::write(damaged, b"corrupt").unwrap();
    let repaired = build(&root, &flags, 42);
    assert!(repaired.contains("reused, 1 compiled"), "{repaired}");
    assert!(!repaired.contains("0 reused,"), "{repaired}");
    assert!(build(&root, &flags, 42).contains("source + object cache hit"));

    fs::write(
        &input,
        src.replace("leaf_86(x:i32)->i32{x+1}", "leaf_86(x:i32)->i32{x+2}"),
    )
    .unwrap();
    let edit = build(&root, &flags, 43);
    assert!(
        edit.contains("reused, 1 compiled") && !edit.contains("0 reused,"),
        "{edit}"
    );
    let single = build(&root, &["-O2", "--codegen-units=1"], 43);
    assert!(single.contains("0 reused, 1 compiled"), "{single}");
    let auto = build(&root, &["-O2"], 43);
    assert!(auto.contains("0 reused, 1 compiled"), "{auto}");
    assert!(build(&root, &flags, 43).contains("source + object cache hit"));
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn changing_an_imported_leaf_rebuilds_each_inlining_caller() {
    let root = std::env::temp_dir().join(format!("deox-opt-import-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    let mut src = String::from(
        "extern fn getpid()->i32;
        fn leaf(x:i32)->i32{x+1}
        fn wrapper(x:i32)->i32{leaf(x)}
        fn main()->i32{let p=getpid();let mut x=p;",
    );
    for _ in 0..20 {
        src += "x=wrapper(x);";
    }
    src += "x-p}";
    let input = root.join("app.dx");
    let flags = ["-O2", "--codegen-units=2"];
    fs::write(&input, &src).unwrap();
    let first = build(&root, &flags, 20);
    assert!(first.contains("0 reused, 2 compiled"), "{first}");
    assert!(build(&root, &flags, 20).contains("source + object cache hit"));
    fs::write(&input, src.replace("x+1", "x+2")).unwrap();
    let edited = build(&root, &flags, 40);
    assert!(edited.contains("0 reused, 2 compiled"), "{edited}");
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn native_units_keep_private_symbols_distinct_and_pass_c_callbacks() {
    let root = std::env::temp_dir().join(format!("deox-opt-abi-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    fs::write(
        root.join("host.c"),
        "
        int helper(int n) { return n+1; }
        int host(int (*f)(int)) { return f(helper(39)); }
    ",
    )
    .unwrap();
    let obj = root.join("host.o");
    assert!(
        Command::new("clang")
            .arg("-c")
            .arg(root.join("host.c"))
            .arg("-o")
            .arg(&obj)
            .status()
            .unwrap()
            .success()
    );
    fs::write(
        root.join("app.dx"),
        r#"
        type Callback = extern "C" fn(i32)->i32;
        extern "C" fn host(f:Callback)->i32;
        fn helper(n:i32)->i32 { n+2 }
        fn main()->i32 {
            let cb:Callback = [] |n| { helper(n) };
            host(cb)
        }
    "#,
    )
    .unwrap();
    let link = ["--link", obj.to_str().unwrap()];
    let result = build(&root, &["-O2", "--codegen-units=24", link[0], link[1]], 42);
    assert!(!result.contains("0 reused, 1 compiled"), "{result}");
    let debug = build(&root, &link, 42);
    if debug.contains("LLVM debug codegen") {
        build(&root, &["--function-cache", link[0], link[1]], 42);
    }
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn optimized_units_support_owning_values_closures_and_coroutines() {
    let root = std::env::temp_dir().join(format!("deox-opt-app-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    for src in [
        include_str!("../../../examples/async.dx"),
        include_str!("../../../examples/closures.dx"),
        include_str!("../../../examples/gui.dx"),
    ] {
        fs::write(root.join("app.dx"), src).unwrap();
        build(&root, &["-O2", "--codegen-units=5"], 42);
    }
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn edited_unit_and_corrupt_executable() {
    let root = std::env::temp_dir().join(format!("deox-units-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    let mut src = String::from("extern fn getpid()->i32;\n");
    for i in 0..100 {
        src += &format!("fn fn_{i}(x:i32)->i32{{x+1}}\n")
    }
    src += "fn main()->i32{let p=getpid();let mut n=p;\n";
    for i in 0..100 {
        src += &format!("n=fn_{i}(n);\n")
    }
    src += "n-p-58}";
    let input = root.join("app.dx");
    fs::write(&input, &src).unwrap();
    let first = build(&root, &[], 42);
    let fast = first.contains("LLVM debug codegen");
    let second = build(&root, &[], 42);
    assert!(second.contains("source + object cache hit"), "{second}");
    if fast {
        assert!(
            first.contains("debug units: 0 reused, 3 compiled"),
            "{first}"
        );
        assert!(second.contains("executable cache hit"), "{second}");
        let exe = fs::read_dir(root.join("cache"))
            .unwrap()
            .map(|e| e.unwrap().path())
            .find(|p| p.extension().unwrap() == "dxe")
            .unwrap();
        fs::write(exe, b"bad data").unwrap();
        let repaired = build(&root, &[], 42);
        assert!(
            repaired.contains("object cache hit") && !repaired.contains("executable cache hit")
        );
    }
    fs::write(
        input,
        src.replace("fn_70(x:i32)->i32{x+1}", "fn_70(x:i32)->i32{x+2}"),
    )
    .unwrap();
    let edited = build(&root, &[], 43);
    if fast {
        assert!(
            edited.contains("debug units: 2 reused, 1 compiled"),
            "{edited}"
        );
        assert!(!edited.contains("executable cache hit"));
    }
    build(&root, &["--backend=llvm"], 43);
    build(&root, &["-O2"], 43);
    assert!(build(&root, &[], 43).contains("source + object cache hit"));
    fs::remove_dir_all(root).unwrap()
}

#[test]
fn link_cache_keeps_only_the_latest_executable_per_entry_and_mode() {
    let root = std::env::temp_dir().join(format!("deox-link-cache-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    let input = root.join("app.dx");
    let write = |n| fs::write(&input, format!("fn main()->i32{{{n}}}")).unwrap();
    let count = || {
        fs::read_dir(root.join("cache"))
            .unwrap()
            .filter(|entry| {
                entry
                    .as_ref()
                    .unwrap()
                    .path()
                    .extension()
                    .is_some_and(|s| s == "dxe")
            })
            .count()
    };
    write(40);
    let first = build(&root, &[], 40);
    if first.contains("LLVM debug codegen") {
        let flags = ["--function-cache"];
        for n in [41, 42, 43, 41] {
            write(n);
            assert!(!build(&root, &flags, n).contains("executable cache hit"));
            assert!(build(&root, &flags, n).contains("executable cache hit"));
            assert_eq!(count(), 1);
        }
        build(&root, &["-O2"], 41);
        assert_eq!(count(), 2);
        assert!(build(&root, &flags, 41).contains("executable cache hit"));
        let other = root.join("other");
        fs::create_dir(&other).unwrap();
        std::os::unix::fs::symlink(root.join("cache"), other.join("cache")).unwrap();
        fs::write(other.join("app.dx"), "fn main()->i32{44}").unwrap();
        build(&other, &flags, 44);
        assert_eq!(count(), 3);
        assert!(build(&root, &flags, 41).contains("executable cache hit"));
    }
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn function_cache_reuses_unmodified_callers() {
    let root = std::env::temp_dir().join(format!("deox-fn-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    let src = "extern fn getpid()->i32; fn change(x:i32)->i32{x+41} fn main()->i32{let x=getpid();change(x)-x}";
    let input = root.join("app.dx");
    fs::write(&input, src).unwrap();
    if build(&root, &[], 41).contains("LLVM debug codegen") {
        let flags = ["--function-cache"];
        let first = build(&root, &flags, 41);
        assert!(first.contains("0 reused, 2 compiled"), "{first}");
        fs::write(&input, src.replace("x+41", "x+42")).unwrap();
        let second = build(&root, &flags, 42);
        assert!(second.contains("1 reused, 1 compiled"), "{second}");
        assert!(build(&root, &flags, 42).contains("source + object cache hit"));
        fs::write(&input, include_str!("../../../examples/restart.dx")).unwrap();
        build(&root, &flags, 42);
    }
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn literal_edits_only_recompile_their_users() {
    let root = std::env::temp_dir().join(format!("deox-text-{}", std::process::id()));
    fs::create_dir_all(&root).unwrap();
    let input = root.join("app.dx");
    let original = include_str!("../../../examples/gui.dx")
        .lines()
        .filter(|line| !line.contains("assert(str::eq("))
        .collect::<Vec<_>>()
        .join("\n");
    let run = |flags: &[&str], label: &str, source: String| {
        fs::write(&input, source).unwrap();
        let result = Command::new(env!("CARGO_BIN_EXE_deox"))
            .env_remove("LD_LIBRARY_PATH")
            .current_dir(&root)
            .args([
                "build",
                "app.dx",
                "--timings",
                "--cache-dir",
                "cache",
                "-o",
                "app",
            ])
            .args(flags)
            .output()
            .unwrap();
        let log = String::from_utf8(result.stderr).unwrap();
        assert!(result.status.success(), "{log}");
        let app = Command::new(root.join("app")).output().unwrap();
        assert_eq!(app.status.code(), Some(42));
        assert_eq!(
            String::from_utf8(app.stdout).unwrap(),
            format!("{label}: 42  Progress: 50.00%  Color: #FFACE0FF\n")
        );
        log
    };
    for flags in [&[][..], &["--function-cache"][..]] {
        let initial = run(flags, "Count", original.clone());
        if !initial.contains("LLVM debug codegen") {
            break;
        }
        for label in ["Items", "合计"] {
            let edited = run(
                flags,
                label,
                original.replace("Count:", &format!("{label}:")),
            );
            assert!(
                edited.contains("reused, 1 compiled") && !edited.contains("debug units: 0 reused,"),
                "{edited}"
            );
        }
        // One more literal in next() renumbers the caller's global strings.
        let edited = run(
            flags,
            "Items",
            original.replace("Count: {}", r#"{}: {}"#).replace(
                "state.count,state.progress",
                r#""Items",state.count,state.progress"#,
            ),
        );
        assert!(
            edited.contains("reused, 1 compiled") && !edited.contains("debug units: 0 reused,"),
            "{edited}"
        );
    }
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn copy_factories_keep_call_order_and_addressed_locals() {
    let src = r#"
        struct Item {left:i32, right:i32, extra:i32}
        impl Copy for Item {}
        fn item(a:i32, b:i32)->Item { Item(b, a, 5) }
        fn read(v:Item)->i32 { v.left*10+v.right+v.extra }
        fn step(log:&mut i32, digit:i32)->i32 {
            *log=*log*10+digit;
            digit
        }
        fn main()->i32 {
            let mut log=0;
            let value=read(item(step(&mut log,1),step(&mut log,2)));
            let p=&mut log;
            *p=*p+4;
            value+log
        }
    "#;
    let code = ir(src);
    let main = code
        .split("define i32 @main(")
        .nth(1)
        .unwrap()
        .split("\n}")
        .next()
        .unwrap();
    assert_eq!(main.matches("alloca").count(), 1, "{main}");
    assert_eq!(main.matches("@step(").count(), 2, "{main}");
    assert!(!code.contains("@item("), "{code}");
    let root = std::env::temp_dir().join(format!("deox-factories-{}", std::process::id()));
    fs::create_dir_all(&root).unwrap();
    fs::write(root.join("app.dx"), src).unwrap();
    build(&root, &["-O0"], 42);
    build(&root, &["-O2"], 42);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn copy_factories_with_checks_or_loads_are_not_elided() {
    let code = ir(r#"
        struct Item { n:i32 }
        impl Copy for Item {}
        fn checked(n:i32)->Item {assert(n>0); Item(n)}
        fn from_ref(n:&i32)->Item {Item(*n)}
        fn main()->i32 {
            let a=checked(21);
            let b=from_ref(&a.n);
            a.n+b.n
        }
    "#);
    assert!(code.contains("call %S0 @checked("));
    assert!(code.contains("call %S0 @from_ref("));
    assert!(code.contains("call void @llvm.trap()"));
}
