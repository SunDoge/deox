use deox_compiler::{Sources, Timer, target::Target};
use std::{
    fs,
    os::unix::process::ExitStatusExt,
    path::PathBuf,
    process::{Command, Output},
};

const DX: &str = env!("CARGO_BIN_EXE_deox");

fn assert_trapped(out: Output, label: &str) {
    // On x86 LLVM lowers trap to ud2. A segmentation fault would mean the
    // bad pointer reached an actual dereference instead of the guard.
    if cfg!(target_arch = "x86_64") {
        assert_eq!(out.status.signal(), Some(4), "{label}: {}", out.status);
    } else {
        assert!(out.status.signal().is_some(), "{label}: {}", out.status);
    }
}

struct Case(PathBuf);
impl Case {
    fn new(label: &str, src: &str) -> Self {
        let path = std::env::temp_dir().join(format!("dx-cffi-{label}-{}", std::process::id()));
        fs::create_dir_all(&path).unwrap();
        fs::write(path.join("main.dx"), src).unwrap();
        Self(path)
    }
    fn run(&self, cmd: &str, args: &[&str], code: i32) -> Output {
        let mut command = Command::new(cmd);
        if cmd == DX {
            command.env_remove("LD_LIBRARY_PATH");
        }
        let out = command.current_dir(&self.0).args(args).output().unwrap();
        assert_eq!(
            out.status.code(),
            Some(code),
            "{cmd} {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        out
    }
    fn c(&self, text: &str) {
        fs::write(self.0.join("host.c"), text).unwrap();
        self.run("clang", &["-c", "host.c"], 0);
    }
    fn native(&self, status: i32, stdout: &str) {
        for mode in [
            &["-O0"][..],
            &["-O2"],
            &["--sanitize=all"],
            &["--function-cache", "--cache-dir", "cache"],
        ] {
            if mode[0] == "--function-cache" && option_env!("DEOX_DEBUG_WORKER").is_none() {
                continue;
            }
            let mut args = vec!["build", "main.dx", "-o", "app"];
            args.extend_from_slice(mode);
            if self.0.join("host.o").exists() {
                args.extend(["--link", "host.o"]);
            }
            self.run(DX, &args, 0);
            let out = self.run("./app", &[], status);
            assert_eq!(out.stdout, stdout.as_bytes());
        }
    }
}
impl Drop for Case {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn file_handle_is_opaque_and_dropped() {
    let case = Case::new("file", include_str!("../../../examples/cffi/file.dx"));
    case.run(DX, &["check", "main.dx", "--strict"], 0);
    case.native(0, "Hello from Deox\n");
}

#[test]
fn strings_and_existing_library_symbols() {
    let case = Case::new(
        "strings",
        r#"
        import std::ffi;
        import std::io;
        import std::memory as mem;
        import std::core;
        extern "C" {
            fn strlen(p:*const u8)->ffi::size_t;
            fn strchr(p:*const u8,c:i32)->core::Option<*const u8>;
            fn memset(p:*mut (),byte:i32,n:usize)->*mut ();
            fn write(fd:i32,p:*const (),count:usize)->ffi::ssize_t;
            fn calloc(n:usize,size:usize)->core::Option<*mut ()>;
            fn free(p:*mut ());
        }
        fn find(s:*const u8, c:i32)->core::Option<u8> {
            let p=strchr(s,c)?;
            core::Option::Some(*p)
        }
        fn main()->i32 {
            let text=c"Deox";
            assert(strlen(c"")==0 && strlen(c"你好")==6);
            let core::Option::Some(c)=strchr(text,120) else {return 1;};
            assert(c==ffi::offset(text,3) && text==ffi::offset(c,-3));
            assert(core::unwrap_or(find(text,120),0)==120 && core::unwrap_or(find(text,42),0)==0);
            if let core::Option::Some(v)=ffi::c_str(text,4) {return 2;}
            let core::Option::Some(v)=ffi::c_str(text,5) else {return 3;};
            let core::Result::Ok(s)=ffi::CString::new(v) else {return 4;};
            assert(strlen(s.as_ptr())==4 && s.as_bytes_with_nul()[4]==0);
            let core::Result::Err(err)=ffi::CString::new("x\0y") else {return 5;};
            let ffi::CStringError::InteriorNul(pos)=err else {return 6;};
            assert(pos==1);
            if let core::Result::Ok(bad)=ffi::CString::new_in(mem::limited_allocator(4),v) {return 7;}
            let mut data=[0u8;4];
            let addr=ffi::as_mut_ptr(&mut data[0..4]);
            let p=ffi::cast::<u8>(memset(ffi::cast::<()>(addr),42,4));
            *p+=1;
            let part=ffi::from_raw_parts_mut(p,4);
            assert(part[0]==43);
            part[0]=42;
            let empty=mem::Vec::<i32>::new();
            assert(ffi::addr(ffi::as_ptr(empty.as_slice()))!=0);
            let core::Option::Some(z)=calloc(4,1) else {return 8;};
            assert(*ffi::cast::<i32>(z)==0);
            free(z);
            assert(write(1,ffi::cast::<()>(s.as_ptr()),s.len())==4);
            io::println(" {}",s.as_bytes());
            i32(*addr)
        }
    "#,
    );
    case.native(42, "Deox Deox\n");
    let ir = case.run(DX, &["build", "main.dx", "--emit=llvm-ir"], 0);
    let ir = String::from_utf8(ir.stdout).unwrap();
    for decl in [
        "declare i64 @write(",
        "declare ptr @calloc(",
        "declare void @free(",
        "declare ptr @strchr(ptr, i32)",
    ] {
        assert_eq!(ir.matches(decl).count(), 1, "{decl}");
    }
}

#[test]
fn nullable_pointers_keep_the_c_layout_in_nested_records_and_out_parameters() {
    let case = Case::new(
        "option",
        r#"
        import std::core;
        import std::ffi;
        #[repr(C)] struct Node { value:i32, next:core::Option<*mut Node> }
        extern "C" fn redirect(slot:&mut core::Option<*mut Node>, value:core::Option<*mut Node>)->core::Option<*mut Node>;
        extern "C" fn verify(node:*const Node, size:usize)->i32;
        fn main()->i32 {
            assert(size_of::<core::Option<*mut Node>>()==size_of::<usize>());
            let mut a=Node(40,core::Option::None());
            let p=ffi::as_mut_ptr(&mut a);
            let mut slot:core::Option<*mut Node>=core::Option::None();
            if let core::Option::Some(q)=redirect(&mut slot,core::Option::Some(p)) {return 1;}
            match slot {core::Option::Some(ref v)=>assert(*v==p),core::Option::None=>assert(false)}
            let core::Option::Some(q)=redirect(&mut slot,core::Option::None()) else {return 2;};
            (*q).value+=2;
            (*p).next=core::Option::Some(q);
            let core::Option::Some(other)=(*p).next else {return 3;};
            verify(ffi::as_ptr(other),usize(size_of::<Node>()))
        }
    "#,
    );
    case.c(r#"
        #include <stddef.h>
        typedef struct Node { int value; struct Node *next; } Node;
        Node *redirect(Node **s, Node *v) {Node *old = *s; *s = v; return old;}
        int verify(const Node *p,size_t size) {return p->next==p && sizeof(Node)==size ? p->value:0;}
    "#);
    case.native(42, "");
}

#[test]
fn invalid_nonnull_import_traps_even_if_unused() {
    for (label, t) in [("ptr", "*const i32"), ("ref", "&i32")] {
        let source = format!("extern fn missing()->{t};fn main()->i32{{let v=missing();42}}");
        let case = Case::new(label, &source);
        case.c("int *missing(void){ return 0; }");
        for opt in ["-O0", "-O2"] {
            case.run(
                DX,
                &["build", "main.dx", "--link", "host.o", opt, "-o", "app"],
                0,
            );
            let out = Command::new(case.0.join("app"))
                .current_dir(&case.0)
                .output()
                .unwrap();
            assert_trapped(out, &format!("{label} {opt}"));
        }
    }
}

#[test]
fn guards_foreign_slots_fields_callback_environment_and_borrows() {
    let case = Case::new(
        "guards",
        r#"
        import std::ffi;
        import std::core;
        import std::memory as mem;
        #[repr(C)] struct View { data:*const i32 }
        type Get = extern "C" fn()->*const i32;
        extern "C" {
            fn mode()->i32;
            fn clear_ptr(out:&mut *const i32);
            fn clear_view(out:&mut View);
            fn visit(cb:impl Fn(i32)->i32)->i32;
            fn bad_ref()->&i32;
            fn missing()->Get;
            fn bad_result()->Get;
            fn bad_arg(f:extern "C" fn(*const i32)->i32)->i32;
            fn clear_callback(slot:&mut Get);
        }
        fn main()->i32 {
            let n=42;
            let mut ptr=ffi::as_ptr(&n);
            let choice=mode();
            if choice==0 {clear_ptr(&mut ptr);return i32(ffi::addr(ptr));}
            if choice==1 {
                let mut v=View(ptr);
                clear_view(&mut v);
                return i32(ffi::addr(v.data));
            }
            if choice==2 {return visit([] |x:i32| {x});}
            if choice==3 {let p=bad_ref();return 1;}
            if choice==4 {
                let bad=ffi::from_raw_parts(ptr,9223372036854775807usize);
                return i32(bad.len());
            }
            if choice==5 {
                let bytes=ffi::cast::<u8>(ptr);
                let zero=ffi::offset(bytes,0isize-isize(ffi::addr(bytes)));
                return i32(ffi::addr(zero));
            }
            if choice==6 || choice==7 {
                let mut values=mem::Vec::<*const i32>::new();
                values.push(ptr);
                clear_ptr(values.get_mut(0));
                if choice==6 {
                    let core::Option::Some(p)=values.pop() else {return 2;};
                    return i32(ffi::addr(p));
                }
                return i32(ffi::addr(values.replace(0,ptr)));
            }
            if choice==8 { let f=missing(); return 1; }
            if choice==9 { let f=bad_result(); let value=f(); return 1; }
            if choice==10 { return bad_arg([] |p| {1}); }
            if choice==11 {
                let mut f=bad_result();
                clear_callback(&mut f);
                return *f();
            }
            *ptr
        }
    "#,
    );
    case.c(r#"
        #include <stdlib.h>
        int mode(void) {return atoi(getenv("BAD_MODE"));}
        void clear_ptr(const int **p) {*p = 0;}
        struct View {const int *data;};
        void clear_view(struct View *p) {p->data = 0;}
        int visit(void *env, int (*cb)(void *, int)) {return cb(0, 42);}
        int *bad_ref(void) {return (int *)1;}
        typedef const int *(*Get)(void);
        Get missing(void) {return 0;}
        const int *broken(void) {return 0;}
        Get bad_result(void) {return broken;}
        int bad_arg(int (*f)(const int *)) {return f(0);}
        void clear_callback(Get *slot) {*slot = 0;}
    "#);
    for opt in ["-O0", "-O2"] {
        case.run(
            DX,
            &["build", "main.dx", "--link", "host.o", opt, "-o", "app"],
            0,
        );
        for mode in 0..=12 {
            let out = Command::new(case.0.join("app"))
                .current_dir(&case.0)
                .env("BAD_MODE", mode.to_string())
                .output()
                .unwrap();
            if mode == 12 {
                assert_eq!(out.status.code(), Some(42));
            } else {
                assert_trapped(out, &format!("{opt} mode {mode}"));
            }
        }
    }
}

#[test]
fn native_c_function_pointers_cross_both_ways_and_option_is_one_word() {
    let case = Case::new(
        "callbacks",
        include_str!("../../../tests/cffi/callbacks.dx"),
    );
    case.c(include_str!("../../../tests/cffi/callbacks.c"));
    case.run(
        DX,
        &["check", "main.dx", "--all", "--borrow", "--strict"],
        0,
    );
    case.native(42, "");
    let bindings = case.run(DX, &["build", "main.dx", "--emit=rust"], 0);
    fs::write(case.0.join("bindings.rs"), bindings.stdout).unwrap();
    fs::write(
        case.0.join("rust.rs"),
        r#"
        include!("bindings.rs");
        unsafe extern "C" fn sub(x:i16,y:u8)->i32 {i32::from(x)-i32::from(y)}
        unsafe extern "C" fn provider(_:i32)->Option<unsafe extern "C" fn(i16,u8)->i32> {
            Some(sub)
        }
        const _:host = provider;
        const _:Table = Table {fun:None};
        const _:Table = Table {fun:Some(sub)};
    "#,
    )
    .unwrap();
    case.run(
        "rustc",
        &["--edition=2024", "--crate-type=lib", "rust.rs"],
        0,
    );
}

#[test]
fn rejects_null_and_incompatible_pointers_at_compile_time() {
    for (src, expected) in [
        ("fn main()->i32{let p:*const i32=null;0}", "non-null"),
        ("fn main()->i32{let r:&i32=null;0}", "non-null"),
        (
            r#"fn main()->i32{let v=1;let f:extern "C" fn(i32)->i32=[v]|x|{x+v};0}"#,
            "empty capture list",
        ),
        (
            r#"fn main()->i32{let f:extern "C" fn(i32)->i32=[]|x:u8|{i32(x)};0}"#,
            "incompatible closure",
        ),
        (
            r#"fn main()->i32{let f:extern "C" fn(i32)->i32=[]|x|{x};f()}"#,
            "pointer argument count",
        ),
        (
            r#"fn main()->i32{let f:extern "C" fn()->i32=null;0}"#,
            "non-null",
        ),
        (
            r#"type F=extern "C" fn(&i32);fn main()->i32{0}"#,
            "C function pointers require",
        ),
        (
            r#"import std::core;extern fn abs(x:i32)->i32;fn main()->i32{let abs:core::Option<extern "C" fn(i32)->i32>=core::Option::None();abs(0)}"#,
            "unwrap the optional",
        ),
        (
            "import std::core;fn main()->i32{let p:*const i32=core::Option::<*const i32>::None();0}",
            "Unwrap the Option",
        ),
        (
            r#"import std::core;extern fn accept(p:core::Option<*const u8>);fn main()->i32{accept(c"x");0}"#,
            "core::Option::Some",
        ),
        (
            "import std::core;extern fn accept(p:*const i32);extern fn maybe()->core::Option<*const i32>;fn main()->i32{accept(maybe());0}",
            "requires a non-null pointer",
        ),
        (
            "import std::ffi;fn main()->i32{let p=ffi::cast::<i32>(0usize);0}",
            "invalid C pointer",
        ),
        (
            "import std::core;import std::ffi;extern fn maybe()->core::Option<*const i32>;fn main()->i32{i32(ffi::addr(maybe()))}",
            "Unwrap the Option",
        ),
        (r#"fn main()->i32{let s=c"hi\0";0}"#, "interior NUL"),
        (r#"fn main()->i32{let p=c"x";*p=1;0}"#, "*const pointer"),
        (r#"fn main()->i32{let p:*mut u8=c"x";0}"#, "E0109"),
        (
            "import std::core;extern fn maybe()->core::Option<*const i32>;fn main()->i32{*maybe()}",
            "unwrap the optional pointer",
        ),
        (
            "extern fn bad(p:*const ()); fn main()->i32{bad(0);0}",
            "Integers cannot be used as pointers",
        ),
        (
            "extern fn bad()->*const ();fn main()->i32{*bad()}",
            "non-void",
        ),
        (
            "struct User{x:i32} extern fn bad(p:*const User);fn main()->i32{0}",
            "E0504",
        ),
        (
            "extern type File;extern fn bad(p:File);fn main()->i32{0}",
            "opaque",
        ),
        (
            "extern type File;extern fn f()->*mut File;fn main()->i32{*f()}",
            "non-void",
        ),
        (
            "extern type File;extern type Other;extern fn f()->*mut File;extern fn g(p:*mut Other);fn main()->i32{g(f());0}",
            "E0103",
        ),
        (
            r#"extern "C" {fn f(x:i32);#[link_name("f")]fn g(x:f32);}fn main()->i32{0}"#,
            "conflicting C signatures",
        ),
        (
            r#"#[link_name("bad-name")] extern fn f();fn main()->i32{0}"#,
            "C identifier",
        ),
    ] {
        let msg = Sources::load("bad.dx", src)
            .unwrap()
            .check(&mut Timer::new(false), false, false)
            .unwrap_err();
        assert!(msg.contains(expected), "{src}\n{msg}");
    }
}

#[test]
fn rust_receives_one_pointer_for_an_option_and_checks_exports() {
    let case = Case::new(
        "rust",
        r#"
        import std::core;
        extern "C" { type Handle; fn make()->core::Option<*mut Handle>; }
        #[repr(C)] struct Record { byte:i8, wide:u16, handle:core::Option<*mut Handle> }
        #[export] fn query(out:&mut Record, val:core::Option<*mut Handle>)->core::Option<*mut Handle> {
            out.byte=-127;
            out.wide=65535;
            out.handle=val;
            make()
        }
        #[export] fn require(handle:*const Handle)->i32 {42}
    "#,
    );
    case.run(
        DX,
        &[
            "build",
            "main.dx",
            "--emit=staticlib",
            "--rust-bindings",
            "bindings.rs",
            "-O2",
            "-o",
            "libdx.a",
        ],
        0,
    );
    fs::write(
        case.0.join("host.rs"),
        r#"
        mod dx { include!("bindings.rs"); }
        #[unsafe(no_mangle)]
        extern "C" fn make()->*mut dx::Handle {std::ptr::null_mut()}
        const _:dx::make=make;
        fn main() {
            unsafe {
                if std::env::args().len()>1 {dx::require(std::ptr::null()); return}
                let mut record=dx::Record {byte:0,wide:0,handle:std::ptr::null_mut()};
                let mut value=42;
                let ptr=std::ptr::from_mut(&mut value).cast::<dx::Handle>();
                assert!(dx::query(&mut record,ptr).is_null());
                assert_eq!((record.byte,record.wide,record.handle),(-127,65535,ptr));
                assert_eq!(dx::require(ptr),42);
            }
        }
    "#,
    )
    .unwrap();
    case.run(
        "rustc",
        &[
            "--edition=2024",
            "host.rs",
            "-C",
            "link-arg=libdx.a",
            "-o",
            "host",
        ],
        0,
    );
    case.run("./host", &[], 0);
    let out = Command::new(case.0.join("host"))
        .current_dir(&case.0)
        .arg("bad")
        .output()
        .unwrap();
    assert_trapped(out, "exported pointer");
}

#[test]
fn rust_bindings_preserve_distinct_c_types_with_the_same_short_name() {
    let case = Case::new(
        "rust-names",
        r#"
        import app::one;
        import app::two;
        #[export] fn check(x:*const one::Handle,y:*const two::Handle)->i32 {
            let a=one::open;
            let b=two::open;
            a(x)+b(y)
        }
    "#,
    );
    for name in ["one", "two"] {
        fs::write(
            case.0.join(format!("{name}.dx")),
            format!(
                r#"
            extern "C" {{
                pub type Handle;
                #[link_name("open_{name}")] pub fn open(h:*const Handle)->i32;
            }}
            #[repr(C)] pub struct Record {{ pub ptr:*mut Handle }}
        "#
            ),
        )
        .unwrap();
    }
    case.run(
        DX,
        &["build", "main.dx", "--emit=rust", "-o", "bindings.rs"],
        0,
    );
    fs::write(
        case.0.join("rust.rs"),
        r#"
        include!("bindings.rs");
        const _:unsafe extern "C" fn(*const Handle, *const Handle_2)->i32=check;
        unsafe extern "C" fn one(_: *const Handle)->i32 {1}
        unsafe extern "C" fn two(_: *const Handle_2)->i32 {2}
        const _:open = one;
        const _:open_2 = two;
        pub fn records(a:Record, b:Record_2)->(*mut Handle,*mut Handle_2) {(a.ptr,b.ptr)}
    "#,
    )
    .unwrap();
    case.run(
        "rustc",
        &[
            "--edition=2024",
            "--crate-type=lib",
            "-Dwarnings",
            "rust.rs",
        ],
        0,
    );
}

#[test]
fn c_blocks_obey_module_visibility_and_aliases() {
    let case = Case::new(
        "module",
        r#"
        import app::file;
        import std::core;
        extern "C" fn strlen(p:*const u8)->usize;
        fn main()->i32 {
            let core::Option::Some(h)=file::open() else {return 1;};
            assert(file::close(h)==0);
            i32(file::len_of(c"abc")+strlen(c"x"))+38
        }
    "#,
    );
    fs::write(
        case.0.join("file.dx"),
        r#"
        import std::core;
        extern "C" {
            pub type File;
            #[link_name("tmpfile")] pub fn open()->core::Option<*mut File>;
            #[link_name("fclose")] pub fn close(handle:*mut File)->i32;
            #[link_name("strlen")] pub fn len_of(p:*const u8)->usize;
            fn private();
        }
    "#,
    )
    .unwrap();
    case.native(42, "");
    fs::write(
        case.0.join("main.dx"),
        "import app::file;fn main()->i32{file::private();0}",
    )
    .unwrap();
    let out = case.run(DX, &["check", "main.dx"], 1);
    assert!(String::from_utf8_lossy(&out.stderr).contains("private member"));
}

#[test]
fn c_data_models_follow_the_target() {
    for (target, long, wchar, char_type, word) in [
        ("x86_64-linux-gnu", "i64", "i32", "i8", 8),
        ("x86_64-windows-gnu", "i32", "u16", "i8", 8),
        ("aarch64-linux-musl", "i64", "u32", "u8", 8),
        ("aarch64-macos", "i64", "i32", "i8", 8),
        ("riscv64-linux-gnu", "i64", "i32", "u8", 8),
        ("wasm32-wasi", "i32", "i32", "i8", 4),
    ] {
        let src = format!(
            r#"
            import std::ffi;
            import std::core;
            type Count = ffi::c_ulong;
            fn main()->i32 {{
                comptime {{
                    assert(ffi::c_long(42usize)==42);
                    assert(Count(1024usize)==1024);
                    assert(same_type::<ffi::c_long,{long}>());
                    assert(same_type::<ffi::wchar_t,{wchar}>());
                    assert(same_type::<ffi::c_char,{char_type}>());
                    assert(size_of::<core::Option<*const u8>>()=={word})
                }}
                0
            }}
        "#
        );
        Sources::load("test.dx", &src)
            .unwrap()
            .with_target(Target::parse(target).unwrap())
            .llvm_ir(&mut Timer::new(false), false)
            .unwrap();
    }
}

#[test]
fn named_libraries_relink_without_invalidating_the_object_cache() {
    let case = Case::new(
        "link",
        r#"
        extern "C" fn answer()->i32;
        fn main()->i32 {answer()}
        #[test] fn from_library() {assert(answer()==42)}
    "#,
    );
    let dir = "local sdk";
    fs::create_dir(case.0.join(dir)).unwrap();
    for answer in [3, 42] {
        case.c(&format!("int answer(void){{return {answer};}}"));
        case.run("ar", &["rcs", "local sdk/libanswer.a", "host.o"], 0);
        let out = case.run(
            DX,
            &[
                "build",
                "main.dx",
                "--timings",
                "--cache-dir",
                "cache",
                "-L",
                dir,
                "-lanswer",
                "-o",
                "app",
            ],
            0,
        );
        if answer == 42 {
            let log = String::from_utf8_lossy(&out.stderr);
            assert!(log.contains("object cache hit"), "{log}");
        }
        case.run("./app", &[], answer);
    }
    case.run(
        DX,
        &["test", "main.dx", "--lib-dir", dir, "--lib", "answer"],
        0,
    );
    for (args, expected) in [
        (&["--lib", "../libanswer"][..], "invalid --lib"),
        (&["--lib-dir", "main.dx"], "not a directory"),
        (&["-L", "absent"], "cannot resolve --lib-dir"),
        (&["--emit=obj", "-lz"], "executable output"),
        (
            &["--target", "x86_64-linux-musl", "--framework", "Foundation"],
            "macOS target",
        ),
    ] {
        let args = [&["build", "main.dx"][..], args].concat();
        let out = case.run(DX, &args, 1);
        let log = String::from_utf8_lossy(&out.stderr);
        assert!(log.contains(expected), "{log}");
    }
}
