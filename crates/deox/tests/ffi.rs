use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};
const DX: &str = env!("CARGO_BIN_EXE_deox");
fn temp(label: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!("dx-ffi-{label}-{}", std::process::id()));
    fs::create_dir_all(&root).unwrap();
    root
}
fn run(root: &Path, bin: &str, args: &[&str], expected: i32) {
    let result = Command::new(bin)
        .env("OUT_DIR", root)
        .current_dir(root)
        .args(args)
        .output()
        .unwrap();
    assert_eq!(
        result.status.code(),
        Some(expected),
        "{bin} {args:?}: {}",
        String::from_utf8_lossy(&result.stderr)
    );
}
#[test]
fn narrow_integers_and_signed_counts_match_c() {
    let root = temp("integers");
    fs::write(
        root.join("echo.c"),
        r#"
        #include <stddef.h>
        short echo(signed char a, short b, unsigned short c, ptrdiff_t d) {
            return a == -128 && b == -32768 && c == 65535 && d == -1 ? -42 : 0;
        }
    "#,
    )
    .unwrap();
    fs::write(
        root.join("main.dx"),
        r#"
        import std::math;
        import std::io;
        extern "C" fn echo(a:i8, b:i16, c:u16, d:isize) -> i16;
        fn main()->i32 {
            let a:i8=-128;
            let b:i16=-32768;
            let c=comptime { ~0u16 };
            let d:isize=-1;
            assert(math::abs(b)==b && c+1==0);
            assert((127i8+1)==a && (32767i16+1)==b);
            io::println("{} {} {} {}",a,b,c,d);
            -i32(echo(a,b,c,d))
        }
    "#,
    )
    .unwrap();
    run(&root, "clang", &["-c", "echo.c"], 0);
    for opt in ["-O0", "-O2"] {
        run(
            &root,
            DX,
            &["build", "main.dx", opt, "--link", "echo.o", "-o", "app"],
            0,
        );
        let out = Command::new(root.join("app")).output().unwrap();
        assert_eq!(out.status.code(), Some(42));
        assert_eq!(out.stdout, b"-128 -32768 65535 -1\n");
    }
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn rust_calls_deox_and_deox_calls_back() {
    let root = temp("host");
    fs::write(
        root.join("math.dx"),
        include_str!("../../../examples/ffi/math.dx"),
    )
    .unwrap();
    fs::write(
        root.join("host.rs"),
        include_str!("../../../examples/ffi/host.rs"),
    )
    .unwrap();
    run(&root, DX, &["check", "math.dx", "--strict"], 0);
    run(
        &root,
        DX,
        &["build", "math.dx", "--emit=rust", "-o", "bindings.rs"],
        0,
    );
    for (opt, emit, file, link) in [
        ("-O0", "--emit=obj", "math.o", "link-arg=math.o"),
        ("-O2", "--emit=staticlib", "libmath.a", "link-arg=libmath.a"),
    ] {
        run(&root, DX, &["build", "math.dx", opt, emit, "-o", file], 0);
        run(
            &root,
            "rustc",
            &["--edition=2024", "host.rs", "-C", link, "-o", "host"],
            0,
        );
        run(&root, "./host", &[], 0);
    }
    run(&root, DX, &["build", "math.dx"], 1);
    fs::remove_dir_all(root).unwrap();
}
#[test]
fn deox_relinks_changed_rust_staticlib() {
    let root = temp("client");
    fs::write(
        root.join("client.dx"),
        include_str!("../../../examples/ffi/client.dx"),
    )
    .unwrap();
    let src = include_str!("../../../examples/ffi/provider.rs");
    for (value, status) in [("255", 42), ("123", 0)] {
        fs::write(root.join("provider.rs"), src.replace("255", value)).unwrap();
        run(
            &root,
            "rustc",
            &[
                "--edition=2024",
                "--crate-type=staticlib",
                "provider.rs",
                "-o",
                "libprovider.a",
            ],
            0,
        );
        for opt in ["-O0", "-O2"] {
            run(
                &root,
                DX,
                &[
                    "build",
                    "client.dx",
                    opt,
                    "--cache-dir",
                    "cache",
                    "--link",
                    "libprovider.a",
                    "-o",
                    "client",
                ],
                0,
            );
            run(&root, "./client", &[], status);
        }
    }
    fs::remove_dir_all(root).unwrap();
}
#[test]
fn rejects_nonportable_interfaces() {
    for src in [
        "struct A{x:i32} #[export] fn bad(a:&A)->i32{a.x}",
        "#[repr(C)] struct A{x:i32} #[export] fn bad(a:A)->i32{a.x}",
        "#[repr(C)] struct A{x:&[u8]} fn main()->i32{0}",
        "#[export] fn bad<T>(x:T)->T{x}",
        "extern fn bad()->&[i32]; fn main()->i32{0}",
        "extern fn bad(f:impl Fn(&i32)->()); fn main()->i32{0}",
        "extern fn bad(f:impl FnMut(i32)->&i32); fn main()->i32{0}",
        "extern fn bad(f:impl Copy); fn main()->i32{0}",
        "#[export] fn main()->i32{0}",
    ] {
        let msg = deox_compiler::check_source(
            src,
            "ffi.dx",
            &mut deox_compiler::Timer::new(false),
            false,
        )
        .unwrap_err();
        assert!(msg.contains("E0504"), "{msg}");
    }
}
#[test]
fn cli_accepts_repeated_link_and_reports_choices() {
    let root = temp("cli");
    fs::write(
        root.join("app.dx"),
        "extern fn a()->i32;extern fn b()->i32;fn main()->i32{a()+b()}",
    )
    .unwrap();
    for name in ["a", "b"] {
        fs::write(
            root.join(format!("{name}.c")),
            format!("int {name}(void){{return 21;}}"),
        )
        .unwrap();
        run(&root, "clang", &["-c", &format!("{name}.c")], 0);
    }
    run(
        &root,
        DX,
        &["build", "app.dx", "--link=a.o", "--link", "b.o"],
        0,
    );
    run(&root, "./a.out", &[], 42);
    let result = Command::new(DX).args(["build", "--help"]).output().unwrap();
    assert!(String::from_utf8_lossy(&result.stdout).contains("staticlib"));
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn local_future_roundtrip_and_wake_policy() {
    let root = temp("async");
    fs::write(
        root.join("app.dx"),
        r#"
        import std::task;
        extern "C" fn pending()->u64;
        #[export] async fn flag(b:bool, n:u8)->bool { b && n==255 }
        #[export] async fn nested(x:f32)->f64 {
            let saved=x;
            let view=&saved;
            yield_now();
            if flag(true,255).await { f64(*view) } else {0.0}
        }
        #[export] async fn finish() {yield_now()}
        #[export] async fn listen()->i64 {
            let req=task::from_host(pending());
            task::join(req).await
        }
        #[export] async fn queued()->i64 {
            let req=task::from_host(pending());
            yield_now();
            task::join(req).await
        }
    "#,
    )
    .unwrap();
    fs::write(
        root.join("adapter.rs"),
        include_str!("../../deox-async/src/lib.rs"),
    )
    .unwrap();
    fs::write(
        root.join("host.rs"),
        r#"
        use std::{future::Future, pin::Pin, sync::{Arc, atomic::{AtomicUsize,Ordering::Relaxed}},
                  task::{Context, Poll, Wake, Waker}, cell::RefCell};
        mod dx { include!("bindings.rs"); }
        struct Count(AtomicUsize);
        impl Wake for Count {
            fn wake(self:Arc<Self>) { self.0.fetch_add(1, Relaxed); }
        }
        thread_local! {static LAST:RefCell<Option<Waker>>=const {RefCell::new(None)};}
        static DROPS:AtomicUsize=AtomicUsize::new(0);
        struct Ticket;
        impl Drop for Ticket { fn drop(&mut self){DROPS.fetch_add(1, Relaxed);} }
        #[unsafe(no_mangle)]
        extern "C" fn pending()->u64 {
            let ticket=Ticket;
            deox_async::register(async move {
                let _ticket=ticket;
                std::future::poll_fn(|cx| {
                    LAST.replace(Some(cx.waker().clone()));
                    Poll::Pending
                }).await
            })
        }
        const _:dx::pending=pending;
        fn main(){
            let a=Arc::new(Count(AtomicUsize::new(0)));
            let b=Arc::new(Count(AtomicUsize::new(0)));
            let wa=a.clone().into();
            let wb=b.clone().into();
            let cx=&mut Context::from_waker(&wa);
            unsafe {
                let mut task=dx::nested(42.5);
                assert_eq!(Pin::new(&mut task).poll(cx),Poll::Pending);
                assert_eq!(a.0.load(Relaxed),1);
                let mut moved=Box::pin(task);
                assert_eq!(moved.as_mut().poll(cx),Poll::Ready(42.5));
                let mut unit=Box::pin(dx::finish());
                assert!(unit.as_mut().poll(cx).is_pending());
                assert_eq!(unit.as_mut().poll(cx),Poll::Ready(()));
                assert_eq!(a.0.load(Relaxed),2);
                drop(dx::listen());
                assert_eq!(DROPS.load(Relaxed),0);
                let mut wait=Box::pin(dx::listen());
                assert!(wait.as_mut().poll(cx).is_pending());
                assert!(wait.as_mut().poll(&mut Context::from_waker(&wb)).is_pending());
                assert_eq!(a.0.load(Relaxed),2);
                assert_eq!(b.0.load(Relaxed),0);
                LAST.take().unwrap().wake();
                assert_eq!(b.0.load(Relaxed),1);
                drop(wait);
                assert_eq!(DROPS.load(Relaxed),1);
                let mut queued=Box::pin(dx::queued());
                assert!(queued.as_mut().poll(cx).is_pending());
                drop(queued);
                assert_eq!(DROPS.load(Relaxed),2);
            }
        }
    "#,
    )
    .unwrap();
    run(
        &root,
        "rustc",
        &[
            "--edition=2024",
            "--crate-type=rlib",
            "--crate-name=deox_async",
            "adapter.rs",
        ],
        0,
    );
    run(
        &root,
        DX,
        &["build", "app.dx", "--emit=rust", "-o", "bindings.rs"],
        0,
    );
    for opt in ["-O0", "-O2"] {
        run(
            &root,
            DX,
            &["build", "app.dx", "--emit=staticlib", opt, "-o", "libapp.a"],
            0,
        );
        run(
            &root,
            "rustc",
            &[
                "--edition=2024",
                "host.rs",
                "--extern=deox_async=libdeox_async.rlib",
                "-C",
                "link-arg=libapp.a",
                "-o",
                "host",
            ],
            0,
        );
        run(&root, "./host", &[], 0);
    }
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn native_library_and_rust_abi_share_a_checked_snapshot() {
    let root = temp("snapshot");
    let source = root.join("state.dx");
    let bindings = root.join("bindings.rs");
    let body = r#"
        #[repr(C)] #[persist]
        struct State { #[rename("count")] value:i32 }
        #[export] fn value(s:&State)->i32 { s.value }
    "#;
    fs::write(&source, body).unwrap();
    for (opt, emit) in [("-O0", "obj"), ("-O0", "staticlib"), ("-O2", "staticlib")] {
        let build = || {
            let output = Command::new(DX)
                .current_dir(&root)
                .env_remove("LD_LIBRARY_PATH")
                .args([
                    "build",
                    "state.dx",
                    opt,
                    "--emit",
                    emit,
                    "--cache-dir",
                    "cache",
                    "--rust-bindings",
                    "bindings.rs",
                    "--timings",
                    "-o",
                    "library",
                ])
                .output()
                .unwrap();
            let log = String::from_utf8(output.stderr).unwrap();
            assert!(output.status.success(), "{log}");
            log
        };
        build();
        let expected = fs::read_to_string(&bindings).unwrap();
        assert_eq!(expected.contains("State.count:i32"), opt == "-O0");
        run(
            &root,
            DX,
            &[
                "build",
                "state.dx",
                opt,
                "--emit",
                "rust",
                "-o",
                "separate.rs",
            ],
            0,
        );
        assert_eq!(
            fs::read_to_string(root.join("separate.rs")).unwrap(),
            expected
        );
        let data = fs::read(root.join("library")).unwrap();
        assert!(data.starts_with(if emit == "obj" {
            if cfg!(target_os = "macos") {
                b"\xcf\xfa\xed\xfe"
            } else {
                b"\x7fELF"
            }
        } else {
            b"!<arch>\n"
        }));
        fs::remove_file(&bindings).unwrap();
        let log = build();
        assert!(
            log.contains("source + object cache hit") && log.contains("bindings cache hit"),
            "{log}"
        );
        assert_eq!(fs::read_to_string(&bindings).unwrap(), expected);
        assert_eq!(fs::read(root.join("library")).unwrap(), data);
        for f in fs::read_dir(root.join("cache")).unwrap() {
            let path = f.unwrap().path();
            if path.extension().unwrap() == "dxr" {
                fs::write(path, b"truncated").unwrap();
            }
        }
        assert!(!build().contains("bindings cache hit"));
        assert_eq!(fs::read_to_string(&bindings).unwrap(), expected);
        fs::write(&source, body.replace("fn value(", "fn changed(")).unwrap();
        assert!(!build().contains("bindings cache hit"));
        assert!(
            fs::read_to_string(&bindings)
                .unwrap()
                .contains(r#"#[link_name = "changed"]"#)
        );
        assert!(build().contains("bindings cache hit"));
        fs::write(&source, body).unwrap();
        // The previous object is still available, but its bindings were
        // replaced. A hit on the new ABI here would hand Rust stale symbols.
        let log = build();
        assert!(log.contains("source + object cache hit"), "{log}");
        assert!(!log.contains("bindings cache hit"), "{log}");
        assert_eq!(fs::read_to_string(&bindings).unwrap(), expected);
        assert_eq!(
            fs::read_dir(root.join("cache"))
                .unwrap()
                .filter_map(Result::ok)
                .filter(|f| f.path().extension().is_some_and(|s| s == "dxr"))
                .count(),
            1
        );
    }
    for dest in ["state.dx", "./library"] {
        run(
            &root,
            DX,
            &[
                "build",
                "state.dx",
                "--emit",
                "staticlib",
                "--rust-bindings",
                dest,
                "-o",
                "library",
            ],
            1,
        );
    }
    assert_eq!(fs::read_to_string(&source).unwrap(), body);
    let old = fs::read(&bindings).unwrap();
    fs::write(&source, body.replace("s.value", "unknown")).unwrap();
    run(
        &root,
        DX,
        &[
            "build",
            "state.dx",
            "--emit",
            "staticlib",
            "--rust-bindings",
            "bindings.rs",
            "-o",
            "library",
        ],
        1,
    );
    assert_eq!(fs::read(&bindings).unwrap(), old);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn borrowed_callbacks_share_the_c_declaration_and_drop_captures() {
    let root = temp("callbacks");
    fs::write(
        root.join("callback.dx"),
        r#"
        extern "C" fn call(n:u8, p:impl Fn(u8)->bool, log:impl FnMut(i32)->())->i32;
        struct Owned{v:i32}
        extern "C" fn dropped(n:i32);
        impl Drop for Owned { fn drop(self){ dropped(self.v) } }
        #[export] fn execute()->i32 {
            let x=Owned(42);
            let mut total=0;
            let a=call(42,[move x] |n:u8| {i32(n)==x.v},[&mut total] |v:i32| {total+=v;});
            let b=call(1,[] |n:u8| {n>0},[] |v:i32| {assert(v>0)});
            assert(total==3 && a==42 && b==1);
            a
        }
    "#,
    )
    .unwrap();
    fs::write(root.join("host.rs"),r#"
        mod dx {include!("bindings.rs");}
        use std::sync::atomic::{AtomicI32, Ordering::Relaxed};
        use core::ffi::c_void;
        static DROPPED:AtomicI32=AtomicI32::new(0);
        #[unsafe(no_mangle)]
        extern "C" fn dropped(n:i32) { DROPPED.fetch_add(n, Relaxed); }
        #[unsafe(no_mangle)]
        unsafe extern "C" fn call(n:u8,ctx:*mut c_void,p:Option<unsafe extern "C" fn(*mut c_void,u8)->bool>,
                                   dst:*mut c_void,f:Option<unsafe extern "C" fn(*mut c_void,i32)>)->i32 {
            unsafe { f.unwrap()(dst,1); f.unwrap()(dst,2);
                     if p.unwrap()(ctx,n){n as i32}else{0} }
        }
        const _:dx::call=call;
        const _:dx::dropped=dropped;
        fn main(){
            assert_eq!(unsafe{dx::execute()},42);
            assert_eq!(DROPPED.load(Relaxed),42);
        }
    "#).unwrap();
    for opt in ["-O0", "-O2"] {
        run(
            &root,
            DX,
            &[
                "build",
                "callback.dx",
                opt,
                "--emit=obj",
                "--rust-bindings=bindings.rs",
                "-o",
                "callback.o",
            ],
            0,
        );
        run(
            &root,
            "rustc",
            &[
                "--edition=2024",
                "-Clink-arg=callback.o",
                "host.rs",
                "-o",
                "host",
            ],
            0,
        );
        run(&root, "./host", &[], 0);
    }
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn input_errors_name_the_source_library_or_destination() {
    let root = temp("paths");
    fs::write(root.join("app.dx"), "fn main()->i32{42}").unwrap();
    fs::write(root.join("invalid.dx"), [b'a', 0xff]).unwrap();
    for (args, message) in [
        (vec!["check", "absent.dx"], "cannot read absent.dx"),
        (
            vec!["test", "invalid.dx"],
            "invalid.dx: E0001 invalid UTF-8 at byte 1",
        ),
        (
            vec!["build", "app.dx", "--link", "missing.a"],
            "cannot resolve --link missing.a",
        ),
        (
            vec!["build", "app.dx", "-o", "missing/app"],
            "cannot write missing/app",
        ),
    ] {
        let result = Command::new(DX)
            .args(args)
            .current_dir(&root)
            .output()
            .unwrap();
        let err = String::from_utf8_lossy(&result.stderr);
        assert!(!result.status.success() && err.contains(message), "{err}");
    }
    fs::remove_dir_all(root).unwrap();
}

#[cfg(target_os = "linux")]
#[test]
fn static_sdk_links_only_reachable_sections_from_the_same_member() {
    let root = temp("gc");
    fs::write(
        root.join("provider.c"),
        r#"
        static int n;
        __attribute__((constructor)) static void init(void) { n = 42; }
        int answer(void) {return n;}
        int unused_control(void) {return 99;}
    "#,
    )
    .unwrap();
    fs::write(
        root.join("client.dx"),
        "extern fn answer()->i32; fn main()->i32{answer()}",
    )
    .unwrap();
    run(
        &root,
        "clang",
        &["-ffunction-sections", "-c", "provider.c"],
        0,
    );
    run(&root, "ar", &["rcs", "provider.a", "provider.o"], 0);
    run(
        &root,
        DX,
        &["build", "client.dx", "--link", "provider.a", "-o", "client"],
        0,
    );
    run(&root, "./client", &[], 42);
    let symbols = Command::new("nm")
        .current_dir(&root)
        .arg("--defined-only")
        .arg("client")
        .output()
        .unwrap();
    assert!(symbols.status.success());
    let symbols = String::from_utf8(symbols.stdout).unwrap();
    assert!(symbols.lines().any(|l| l.ends_with(" answer")));
    assert!(!symbols.contains("unused_control"));
    fs::remove_dir_all(&root).unwrap();
}

#[cfg(unix)]
#[test]
fn shared_library_runs_from_c_and_cpp() {
    let root = temp("cdylib");
    fs::write(
        root.join("point.dx"),
        include_str!("../../../examples/ffi/point.dx"),
    )
    .unwrap();
    fs::write(
        root.join("point.c"),
        include_str!("../../../examples/ffi/point.c"),
    )
    .unwrap();
    fs::write(root.join("helper.c"), "int dx_private(void) { return 42; }").unwrap();
    let lib = if cfg!(target_os = "macos") {
        "libpoint.dylib"
    } else {
        "libpoint.so"
    };
    run(
        &root,
        DX,
        &["build", "point.dx", "--emit=c-header", "-o", "standalone.h"],
        0,
    );
    for _ in 0..2 {
        run(
            &root,
            DX,
            &[
                "build",
                "point.dx",
                "--emit=cdylib",
                "--link",
                "helper.c",
                "--cache-dir",
                "cache",
                "--c-header",
                "point.h",
                "--rust-bindings",
                "point.rs",
                "-o",
                lib,
            ],
            0,
        );
        assert_eq!(
            fs::read(root.join("point.h")).unwrap(),
            fs::read(root.join("standalone.h")).unwrap()
        );
        assert!(
            fs::read_to_string(root.join("point.rs"))
                .unwrap()
                .contains("dx_translate")
        );
    }
    let flags = if cfg!(target_os = "macos") {
        "-gU"
    } else {
        "-D"
    };
    let nm = Command::new("nm")
        .current_dir(&root)
        .args([flags, lib])
        .output()
        .unwrap();
    assert!(nm.status.success());
    let exports = String::from_utf8_lossy(&nm.stdout);
    assert!(
        exports.contains("dx_translate") && !exports.contains("dx_private"),
        "{exports}"
    );
    for (language, std) in [("c", "-std=c11"), ("c++", "-std=c++17")] {
        run(
            &root,
            "clang",
            &[
                "-x",
                language,
                std,
                "-Werror",
                "-Wall",
                "-include",
                "point.h",
                "point.c",
                "-L.",
                "-lpoint",
                &format!("-Wl,-rpath,{}", root.display()),
                "-o",
                "host",
            ],
            0,
        );
        run(&root, "./host", &[], 0);
    }
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn c_declarators_and_library_output_validation() {
    let root = temp("cheader");
    fs::write(
        root.join("lib.dx"),
        r#"
        type Callback = extern "C" fn(i32)->i32;
        #[repr(C)] struct Inner { items:[i32;3], func:Callback }
        #[repr(C)] struct Outer { inner:Inner }
        #[export] fn dx_get(b:&Outer)->Callback { b.inner.func }
        #[export] async fn flag(b:bool, n:u8)->bool { b && n==255 }
    "#,
    )
    .unwrap();
    for emit in ["obj", "staticlib"] {
        run(
            &root,
            DX,
            &[
                "build",
                "lib.dx",
                "--emit",
                emit,
                "--c-header",
                "lib.h",
                "-o",
                "lib.bin",
            ],
            0,
        );
        let header = fs::read_to_string(root.join("lib.h")).unwrap();
        assert!(header.contains("flag__deox_poll"));
        assert!(header.contains("int32_t items[3]"));
        assert!(header.contains("int32_t (*dx_get(const Outer *arg0))"));
        for lang in ["c", "c++"] {
            run(
                &root,
                "clang",
                &["-x", lang, "-fsyntax-only", "-Werror", "lib.h"],
                0,
            );
        }
    }
    for path in ["./lib.bin", "lib.dx", "lib.rs"] {
        let out = Command::new(DX)
            .current_dir(&root)
            .args([
                "build",
                "lib.dx",
                "--emit=cdylib",
                "--c-header",
                path,
                "--rust-bindings",
                "lib.rs",
                "-o",
                "lib.bin",
            ])
            .output()
            .unwrap();
        assert!(!out.status.success());
        assert!(String::from_utf8_lossy(&out.stderr).contains("distinct output"));
    }
    fs::remove_dir_all(root).unwrap();
}
