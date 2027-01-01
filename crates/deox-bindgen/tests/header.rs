use std::{fs, path::PathBuf, process::Command};

struct Fixture(PathBuf);

impl Fixture {
    fn new(name: &str, header: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("deox-header-{name}-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        fs::write(dir.join("api.h"), header).unwrap();
        Self(dir)
    }
    fn invoke(&self, args: &[&str], error: Option<&str>) {
        let output = Command::new(env!("CARGO_BIN_EXE_deox-bindgen"))
            .current_dir(&self.0)
            .args(["api.h", "-o", "api"])
            .args(args)
            .output()
            .unwrap();
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert_eq!(
            output.status.code(),
            Some(i32::from(error.is_some())),
            "{args:?} {stderr}"
        );
        if let Some(expected) = error {
            assert!(stderr.contains(expected), "{args:?} {stderr}");
        }
    }
    fn read(&self, path: &str) -> String {
        fs::read_to_string(self.0.join("api").join(path)).unwrap()
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn preserves_nullability_at_each_pointer_level_and_abi_names() {
    let case = Fixture::new(
        "pointers",
        r#"
        typedef struct Session Session;
        typedef Session * _Nullable Maybe;
        Maybe get(Session *);
        const char * _Nullable query(Session * _Nullable * _Nonnull out);
        void take(Session **out, const char * _Nullable label);
        void give(Session * _Nonnull *out);
        void read_ptrs(const char *const *data);
        void * _Nonnull pinned(int);
        char *name(void) __attribute__((returns_nonnull));
        void many(void *a, void *b) __attribute__((nonnull(1)));
        typedef int (*Action)(int);
        typedef struct Registry {
            void (*_Nullable hook)(const char *_Nullable);
            Action _Nonnull run;
        } Registry;
        int apply(Action _Nullable fn, int n);
        int (*_Nullable pick(void))(int);
        void set(void (*_Nonnull cb)(int));
        int type(const int buf[4], long type, unsigned short let);
        extern int other(int) __asm__("abi_v1");
        const char *version(void);
        const char *lookup(const char *);
        void not_selected(int);
    "#,
    );
    case.invoke(
        &[
            "--header",
            "--function",
            "query,get,take,pinned,give,many,read_ptrs",
            "--function",
            "type,name,version,lookup,other",
            "--record",
            "Registry",
            "--function",
            "apply,pick,set",
            "--nonnull-return",
            "version",
            "--nullable-arg",
            "many:2",
        ],
        None,
    );
    let dx = case.read("src/lib.dx");
    for needle in [
        "pub type Session;",
        "fn get(arg1: *mut Session) -> core::Option<*mut Session>;",
        "fn query(out: *mut core::Option<*mut Session>) -> core::Option<*const u8>;",
        "fn take(out: *mut core::Option<*mut Session>, label: core::Option<*const u8>);",
        "fn give(out: *mut *mut Session);",
        "fn read_ptrs(data: *const core::Option<*const u8>);",
        "fn pinned(arg1: i32) -> *mut ();",
        "fn many(a: *mut (), b: core::Option<*mut ()>);",
        "pub hook: core::Option<extern \"C\" fn(core::Option<*const u8>)>,",
        "pub run: extern \"C\" fn(i32) -> i32,",
        "fn apply(fn_: core::Option<extern \"C\" fn(i32) -> i32>, n: i32) -> i32;",
        "fn pick() -> core::Option<extern \"C\" fn(i32) -> i32>;",
        "fn set(cb: extern \"C\" fn(i32));",
        "fn name() -> *mut u8;",
        "fn version() -> *const u8;",
        "fn lookup(arg1: *const u8) -> core::Option<*const u8>;",
        "#[link_name(\"type\")]\n    pub fn type_(buf: *const i32, type_: ffi::c_long, let_: u16) -> i32;",
        "#[link_name(\"abi_v1\")]\n    pub fn other(arg1: i32) -> i32;",
    ] {
        assert!(dx.contains(needle), "missing {needle}\n{dx}");
    }
    assert!(!dx.contains("not_selected"));
}

#[test]
fn selected_layouts_and_integer_constants_follow_the_target() {
    let case = Fixture::new(
        "cross",
        r#"
        #include <common.h>
        typedef struct { uint16_t ids[3]; const char *title; } Item;
        typedef struct Node { Item item; struct Node *next; long n; char *_Nonnull label; } Node;
        size_t read_item(const Node *n);
        #define BIG (0xffffffffffffffffULL)
        #define NEG (-42)
        #define WIDTH (sizeof(long))
        enum { SMALL = START + 1 };
    "#,
    );
    fs::create_dir(case.0.join("SDK include")).unwrap();
    fs::write(
        case.0.join("SDK include/common.h"),
        "typedef __SIZE_TYPE__ size_t; typedef unsigned short uint16_t;",
    )
    .unwrap();
    for (target, triple, size, long, offset) in [
        (
            "native",
            deox_compiler::target::HOST.rust,
            40,
            size_of::<std::ffi::c_long>(),
            16,
        ),
        ("x86_64-linux-gnu", "x86_64-unknown-linux-gnu", 40, 8, 16),
        ("aarch64-macos", "aarch64-apple-darwin", 40, 8, 16),
        ("x86_64-windows-gnu", "x86_64-pc-windows-gnu", 40, 4, 16),
        ("wasm32-wasi", "wasm32-wasip1", 24, 4, 12),
    ] {
        case.invoke(
            &[
                "--header",
                "--target",
                target,
                "-I",
                "SDK include",
                "-DSTART=30",
                "--record",
                "Item,Node",
                "--function",
                "read_item",
                "--constant",
                "BIG,NEG,SMALL,WIDTH",
            ],
            None,
        );
        let abi: serde_json::Value = serde_json::from_str(&case.read("abi.json")).unwrap();
        assert_eq!(abi["target"], triple);
        assert_eq!(abi["exports"]["Node"]["size"], size);
        assert_eq!(abi["exports"]["Node"]["fields"][1]["offset"], offset);
        assert!(
            case.read("deox.toml")
                .contains(&format!("target = \"{triple}\""))
        );
        let dx = case.read("src/lib.dx");
        for expected in [
            "fn read_item(n: *const Node) -> usize;",
            "pub ids: [u16;3],",
            "pub next: core::Option<*mut Node>,",
            "pub label: *mut u8,",
            "fn SMALL() -> i32 { 31 }",
            "fn NEG() -> i32 { -42 }",
            "fn BIG() -> u64 { 18446744073709551615 }",
            &format!("fn WIDTH() -> usize {{ {long} }}"),
        ] {
            assert!(dx.contains(expected), "missing {expected}\n{dx}");
        }
    }
}

#[test]
fn refuses_unknown_abis_and_contradictory_annotations_before_writing() {
    let case = Fixture::new(
        "errors",
        r#"
        struct __attribute__((packed)) Packed {char a; int b;};
        struct Bits {unsigned x:1;};
        struct Padded { _Alignas(16) int field; };
        typedef union {int i; float x;} Tag;
        typedef struct { char *data; } Inner;
        struct Outer { Inner field; };
        void by_value(Inner);
        long double wide(void);
        void cb(void (*f)(char, ...));
        int format(const char *, ...);
        static inline int twice(int i){return i*2;}
        char *_Nullable nullable(char *_Nonnull name);
        int count(int);
        void many(void *a, void *b) __attribute__((nonnull(1)));
        int original(void);
        float redirected(void);
        #define original redirected
        typedef unsigned char int64_t;
        int64_t bad_width(void);
        #define TXT "text"
    "#,
    );
    for (args, message) in [
        ("", "select at least one"),
        ("--function bogus", "no C function"),
        ("--function original", "macro redirects"),
        ("--function by_value", "by value"),
        ("--function wide", "unsupported C scalar"),
        ("--function bad_width", "layout check failed"),
        ("--function cb", "fixed-arity"),
        ("--function format", "fixed-arity"),
        ("--function twice", "static or inline"),
        ("--function count --nonnull-return count", "non-pointer"),
        ("--function count --nullable-arg count:0", "1-based"),
        ("--function count --nullable-arg count:1", "non-pointer"),
        (
            "--function count --nonnull-return missing",
            "requires --function",
        ),
        (
            "--function nullable --nullable-arg nullable:1",
            "explicit nullability",
        ),
        (
            "--function nullable --nonnull-return nullable",
            "explicit nullability",
        ),
        ("--function many --nullable-arg many:1", "nonnull"),
        ("--record Packed", "packing"),
        ("--record Padded", "layout check failed"),
        ("--record Bits", "bitfields"),
        ("--record Tag", "unions"),
        ("--record Outer", "also requires --record"),
        ("--constant TXT", "Clang failed"),
        ("--constant BAD()", "invalid C identifier"),
        ("--clang ./missing --function count", "cannot start"),
    ] {
        let args = std::iter::once("--header")
            .chain(args.split_whitespace())
            .collect::<Vec<_>>();
        case.invoke(&args, Some(message));
    }
    case.invoke(&["--function", "count"], Some("require --header"));
    assert!(!case.0.join("api").exists());
}

#[test]
fn check_is_read_only_and_regeneration_does_not_touch_unmodified_sources() {
    let case = Fixture::new("refresh", "int read_one(void);");
    let args = ["--header", "--function", "read_one"];
    let check = ["--header", "--function", "read_one", "--check"];
    case.invoke(&check, Some("stale or missing"));
    assert!(!case.0.join("api").exists());
    case.invoke(&args, None);
    let file = fs::File::open(case.0.join("api/src/lib.dx")).unwrap();
    file.set_modified(std::time::UNIX_EPOCH).unwrap();
    case.invoke(&check, None);
    case.invoke(&args, None);
    assert_eq!(
        fs::metadata(case.0.join("api/src/lib.dx"))
            .unwrap()
            .modified()
            .unwrap(),
        std::time::UNIX_EPOCH
    );
    let old = case.read("src/lib.dx");
    fs::write(case.0.join("api.h"), "void *read_one(void);").unwrap();
    case.invoke(&check, Some("stale or missing"));
    fs::write(case.0.join("api/deox.toml"), "# user edits").unwrap();
    case.invoke(&args, Some("refusing to overwrite"));
    assert_eq!(case.read("src/lib.dx"), old);
    assert_eq!(case.read("deox.toml"), "# user edits");
}

#[test]
fn infer_c_symbols_and_select_external_functions_by_prefix() {
    let case = Fixture::new(
        "symbols",
        r#"
        typedef struct _Doc Doc;
        typedef struct { int x; int y; } Point;
        typedef unsigned short Key;
        typedef struct { unsigned field:3; } Hidden;
        enum State { FAILED = -1, READY = 3 };
        typedef enum { ROUND = 1, SQUARE = 2 } Shape;
        #define COUNT (sizeof(Point) / sizeof(int))
        Shape draw_shape(Doc *doc, Point *p, Key key);
        enum State draw_status(const Hidden *);
        static inline int draw_inline(void) {return 0;}
        int draw_private(void);
        int type(void);
        int type_(void);
        double unrelated(int, ...);
    "#,
    );
    case.invoke(
        &[
            "--header",
            "--symbol",
            "Doc,Point,Key,State,FAILED,READY,Shape,ROUND,COUNT,type,type_",
            "--opaque",
            "Hidden",
            "--function",
            "draw_*",
        ],
        None,
    );
    let dx = case.read("src/lib.dx");
    for fragment in [
        "pub type Doc;",
        "pub type Hidden;",
        "pub struct Point",
        "pub type Key = u16;",
        "pub type State = i32;",
        "pub type Shape = u32;",
        "fn FAILED() -> i32 { -1 }",
        "fn READY() -> i32 { 3 }",
        "fn ROUND() -> u32 { 1 }",
        "fn COUNT() -> usize { 2 }",
        "fn draw_private() -> i32;",
        "fn draw_shape(doc: *mut Doc, p: *mut Point, key: u16) -> u32;",
        "fn draw_status(arg1: *const Hidden) -> i32;",
        "#[link_name(\"type\")]\n    pub fn type_()",
        "#[link_name(\"type_\")]\n    pub fn type__()",
    ] {
        assert!(dx.contains(fragment), "missing {fragment}\n{dx}");
    }
    assert!(!dx.contains("draw_inline") && !dx.contains("unrelated"));
    case.invoke(
        &["--header", "--function", "draw_inline*"],
        Some("no external C functions"),
    );
    case.invoke(
        &["--header", "--symbol", "Doc", "--record", "Doc"],
        Some("complete C struct"),
    );
    case.invoke(
        &["--header", "--record", "Point", "--opaque", "Point"],
        Some("both --record and --opaque"),
    );
    case.invoke(&["--header", "--symbol", "unrelated"], Some("fixed-arity"));
}

#[test]
fn target_enum_representation_is_shared_by_fields_callbacks_and_constants() {
    let case = Fixture::new(
        "enums",
        r#"
        typedef enum __attribute__((packed)) { SMALL = 0, LARGE = 255 } Byte;
        typedef enum Signed { NEG = -1, POS = 1 } Signed;
        typedef enum { HIGH = 0x100000000ULL } Wide;
        typedef struct { Byte b; Signed s; Wide w; } Data;
        Byte apply(Byte x, Signed (*cb)(Byte));
        Wide wide(Wide x);
    "#,
    );
    case.invoke(
        &["--header", "--symbol", "apply", "--target", "wasm32-wasi"],
        Some("require a native target"),
    );
    for (target, wide) in [
        ("native", "ffi::c_ulong"),
        ("wasm32-wasi", "u64"),
        ("aarch64-macos", "ffi::c_ulong"),
    ] {
        let mut names = "Data,Byte,Signed,Wide,wide,SMALL,LARGE,HIGH,NEG".to_owned();
        if target != "wasm32-wasi" {
            names.push_str(",apply");
        }
        case.invoke(&["--header", "--symbol", &names, "--target", target], None);
        let dx = case.read("src/lib.dx");
        if target != "wasm32-wasi" {
            assert!(
                dx.contains("fn apply(x: u8, cb: extern \"C\" fn(u8) -> i32) -> u8;"),
                "{dx}"
            );
        }
        for fragment in [
            "pub b: u8,",
            "pub s: i32,",
            &format!("pub w: {wide},"),
            "fn LARGE() -> u8 { 255 }",
            "fn NEG() -> i32 { -1 }",
            &format!("fn HIGH() -> {wide} {{ 4294967296 }}"),
            &format!("fn wide(x: {wide}) -> {wide};"),
        ] {
            assert!(dx.contains(fragment), "{target}: missing {fragment}\n{dx}");
        }
    }
}

#[test]
fn pkg_config_rejects_target_and_flag_mistakes() {
    let case = Fixture::new("pkg-config", "int value(void);");
    case.invoke(
        &["--header", "--symbol", "value", "--pkg-config", "a/b"],
        Some("invalid pkg-config package"),
    );
    let output = Command::new(env!("CARGO_BIN_EXE_deox-bindgen"))
        .current_dir(&case.0)
        .env_remove("PKG_CONFIG_LIBDIR")
        .args([
            "--header",
            "api.h",
            "--symbol",
            "value",
            "--pkg-config",
            "zlib",
            "--target",
            "wasm32-wasi",
            "-o",
            "api",
        ])
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("PKG_CONFIG_LIBDIR"));
}
