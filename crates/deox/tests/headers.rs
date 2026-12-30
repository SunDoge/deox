//! Declarative C imports share Clang output, including across source modules.
use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::PathBuf,
    process::{Command, Output},
};

struct Project(PathBuf);

impl Project {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("deox imports {name} {}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        Self(dir)
    }
    fn write(&self, file: &str, text: &str) {
        let path = self.0.join(file);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
    fn program(&self, name: &str, body: &str) {
        self.write(name, &format!("#!/bin/sh\nset -eu\n{body}\n"));
        fs::set_permissions(self.0.join(name), fs::Permissions::from_mode(0o755)).unwrap();
    }
    fn cmd(&self, args: &[&str]) -> Command {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_deox"));
        cmd.current_dir(&self.0)
            .args(args)
            .args(["--cache-dir", "cache", "--timings"])
            .env("PKG_CONFIG", self.0.join("pkg-config"));
        cmd
    }
    fn run(&self, args: &[&str]) -> String {
        output(self.cmd(args).output().unwrap())
    }
    fn fail(&self, args: &[&str], hint: &str) {
        let out = self.cmd(args).output().unwrap();
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            !out.status.success() && stderr.contains(hint),
            "{args:?}: {stderr}"
        );
    }
    fn build(&self, n: i32) -> String {
        let log = self.run(&["build", "src/main.dx", "-o", "demo"]);
        assert_eq!(
            Command::new(self.0.join("demo")).status().unwrap().code(),
            Some(n)
        );
        log
    }
}
impl Drop for Project {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn output(out: Output) -> String {
    let log = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(out.status.success(), "{log}");
    log
}

#[test]
fn discover_one_abi_across_imports_and_link_transitive_native_inputs() {
    let p = Project::new("library");
    p.write("deox.toml", "[dependencies]\nlayer={path='layer'}");
    p.write(
        "layer/deox.toml",
        r#"
        [dependencies.capi]
        header = "mini.h"
        pkg-config = ["mini"]
        nonnull-return = ["get","unreferenced"]
        nullable-arg = ["read_doc:2"]
    "#,
    );
    p.write(
        "sdk files/mini.h",
        r#"
        #ifndef ENABLED
        #error missing pkg-config defines
        #endif
        typedef struct Doc Doc;
        typedef struct { int dx; int dy; } Point;
        enum Mode { EXTRA=2 };
        Doc *get(void);
        int read_doc(Doc *,const char *label, const Point *, enum Mode);
        int type(void);
        int type_(void);
        int never_call(int i,...);
    "#,
    );
    p.write(
        "lib.c",
        r#"
        #include "sdk files/mini.h"
        struct Doc { int value; };
        static Doc data = {35};
        Doc *get(void) { return &data; }
        int read_doc(Doc *d, const char *label, const Point *p, enum Mode m) {
            return (label ? 0 : d->value) + p->dx + p->dy + (int)m;
        }
        int type(void){return 1;}
        int type_(void){return 2;}
    "#,
    );
    output(
        Command::new("clang")
            .current_dir(&p.0)
            .args(["-DENABLED", "-c", "lib.c", "-o", "mini.o"])
            .output()
            .unwrap(),
    );
    output(
        Command::new("llvm-ar")
            .current_dir(&p.0)
            .args(["rcs", "sdk files/libmini.a", "mini.o"])
            .output()
            .unwrap(),
    );
    p.program(
        "pkg-config",
        r#"
        test "$1 $2 $3" = "--cflags --libs mini"
        printf '%s\n' "-D ENABLED=1 -I '$PWD/sdk files' -L'$PWD/sdk files' -lmini"
    "#,
    );
    p.write(
        "layer/src/doc.dx",
        "import capi as ffi; pub fn doc()->*mut ffi::Doc {ffi::get()}",
    );
    p.write("layer/src/lib.dx",r#"
        import app::doc;
        import capi as c;
        import std::ffi;
        import std::core;
        pub fn value()->i32 {
            let pos=c::Point(1,1);
            c::read_doc(doc::doc(),core::Option::None(),ffi::as_ptr(&pos),c::EXTRA())+c::type_()+c::type__()
        }
    "#);
    p.write(
        "src/main.dx",
        r#"
        import layer;
        fn main()->i32 {layer::value()}
        #[test] fn linked(){assert(layer::value()==42)}
    "#,
    );
    let log = p.run(&["check", "src/main.dx", "--strict", "--borrow", "--all"]);
    assert_eq!(log.matches("C header capi translated").count(), 1, "{log}");
    assert!(p.build(42).contains("C header capi cache hit"));
    let log = p.run(&["test", "src/main.dx"]);
    assert!(
        log.contains("1 passed") && log.contains("C header capi cache hit"),
        "{log}"
    );
    p.program("pkg-config", "echo '-Wl,unknown'");
    p.fail(&["check", "src/main.dx"], "unsupported pkg-config flag");
}

#[test]
fn cache_tracks_macros_nested_includes_symbols_target_and_corrupt_entries() {
    let p = Project::new("cache");
    let manifest = "[dependencies.lib]\nheader='include/api.h'\ninclude-dirs=['include']\ndefines=['OFFSET=2']";
    p.write("deox.toml", manifest);
    p.write(
        "include/api.h",
        "#include <values #$.h>\n#define ANSWER (VALUE + OFFSET)\n#define BYTES (sizeof(void*))",
    );
    p.write("include/values #$.h", "#define VALUE 40");
    p.write("src/main.dx", "import lib; fn main()->i32{lib::ANSWER()}");
    assert!(p.build(42).contains("translated"));
    p.write("src/main.dx", "import lib; fn main()->i32{1+lib::ANSWER()}");
    assert!(p.build(43).contains("cache hit"));
    let key = fs::read_dir(p.0.join("cache"))
        .unwrap()
        .map(|e| e.unwrap().path())
        .find(|path| path.extension().is_some_and(|s| s == "dxh"))
        .unwrap();
    fs::write(&key, b"damaged").unwrap();
    assert!(p.build(43).contains("translated"));
    p.write("include/values #$.h", "#define VALUE 41");
    assert!(p.build(44).contains("translated"));
    p.write("deox.toml", &manifest.replace("OFFSET=2", "OFFSET=3"));
    assert!(p.build(45).contains("translated"));
    p.write(
        "src/main.dx",
        "import lib; fn main()->i32{i32(lib::BYTES())}",
    );
    assert!(p.build(8).contains("translated"));
    let cross = ["check", "src/main.dx", "--target", "wasm32-wasi"];
    assert!(p.run(&cross).contains("translated"));
    assert!(p.run(&cross).contains("C header lib cache hit"));
    p.write("include/values #$.h", "#error header changed");
    p.fail(&["check", "src/main.dx"], "header changed");
}

#[test]
fn only_selected_code_requires_clang_and_a_valid_header() {
    let p = Project::new("lazy");
    p.write("deox.toml", "[dependencies.lib]\nheader='bad.h'");
    p.write("bad.h", "#error selected bad.h");
    p.write(
        "src/main.dx",
        r#"
        import lib;
        comptime if build::debug {fn dev()->i32{lib::debug_only()}}
        fn main()->i32 {
            // lib::bad() must not be selected
            let text="lib::also_bad()";
            0
        }
    "#,
    );
    let log = output(
        p.cmd(&["check", "src/main.dx", "--profile", "release"])
            .env("DEOX_BINDGEN_CLANG", "/missing")
            .output()
            .unwrap(),
    );
    assert!(!log.contains("C header"));
    p.fail(&["check", "src/main.dx"], "selected bad.h");
    p.fail(
        &["check", "src/main.dx", "--all", "--profile", "release"],
        "selected bad.h",
    );
    p.write("bad.h", "int unused(int,...);");
    p.run(&["check", "src/main.dx", "--all", "--profile", "release"]);
    p.fail(&["check", "src/main.dx"], "debug_only");
    p.write(
        "src/main.dx",
        "import lib::unknown as api; fn main()->i32{api::value()}",
    );
    p.fail(&["check", "src/main.dx"], "has no submodules");
    p.write(
        "deox.toml",
        "[dependencies.lib]\nheader='bad.h'\ninclude-dir=['somewhere']",
    );
    p.fail(&["check", "src/main.dx"], "unknown field");
}

#[test]
fn newly_installed_header_overrides_an_earlier_cached_search_result() {
    let p = Project::new("overlay");
    p.write(
        "deox.toml",
        "[dependencies.api]\nheader='api.h'\ninclude-dirs=['first','second']",
    );
    p.write("api.h", "#include <version.h>");
    p.write("second/version.h", "#define VALUE 40");
    p.write("src/main.dx", "import api;fn main()->i32{api::VALUE()}");
    p.build(40);
    p.write("first/version.h", "#define VALUE 42");
    assert!(p.build(42).contains("C header api translated"));
    assert!(p.build(42).contains("C header api cache hit"));
}

#[test]
fn link_table_also_applies_to_an_entry_with_only_manual_externs() {
    let p = Project::new("root link");
    p.write(
        "deox.toml",
        "[link]\nlibraries=['example']\nlibrary-dirs=['sdk']",
    );
    p.write(
        "src/main.dx",
        r#"extern "C" fn answer()->i32; fn main()->i32 {answer()}"#,
    );
    p.write("sdk/example.c", "int answer(void) {return 42;}");
    output(
        Command::new("clang")
            .current_dir(&p.0)
            .args(["-c", "sdk/example.c", "-o", "example.o"])
            .output()
            .unwrap(),
    );
    output(
        Command::new("llvm-ar")
            .current_dir(&p.0)
            .args(["rcs", "sdk/libexample.a", "example.o"])
            .output()
            .unwrap(),
    );
    p.build(42);
    p.write("deox.toml", "[link]\nlibraries=['example_missing']");
    p.fail(&["build", "src/main.dx", "-o", "demo"], "example_missing");
    p.write("deox.toml", "[abi]\ntarget='wasm32-wasip1'");
    p.fail(&["check", "src/main.dx"], "package ABI targets");
}
