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
        ("native", "x86_64-unknown-linux-gnu", 40, 8, 16),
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
