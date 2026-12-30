use deox_compiler::{Sources, Timer, compile};
use std::{collections::HashSet, fs, process::Command};

fn ir(code: &str) -> Result<String, String> {
    compile(code, "sites.dx", false, &mut Timer::new(false))
}

/// Read the hidden final argument. Fail even if one call is not a literal.
fn sites(ir: &str, symbol: &str) -> Vec<u64> {
    ir.lines()
        .filter(|l| l.contains(" = call ") && l.contains(symbol))
        .map(|l| {
            l.trim_end_matches(')')
                .rsplit_once(' ')
                .unwrap()
                .1
                .parse()
                .unwrap()
        })
        .collect()
}

#[test]
fn stable_for_source_edits_and_other_callees() {
    let src = r#"
        #[caller_site] fn key(n:i32)->u64 {caller_site()}
        #[caller_site] fn other()->u64 {caller_site()}
        fn draw() { key(1); key(1); }
        fn another() { key(1); }
        fn main()->i32 { draw(); another(); 0 }
    "#;
    let before = sites(&ir(src).unwrap(), "@key(");
    assert_eq!(before.len(), 3);
    assert_eq!(before.iter().collect::<HashSet<_>>().len(), 3);
    let edited = format!(
        "// edited\n\nstruct Extra {{ value: i32 }}\n{}",
        src.replace("key(1);", "other(); key(42);")
    );
    let after = compile(
        &edited,
        "/different/checkout/view.dx",
        false,
        &mut Timer::new(false),
    )
    .unwrap();
    assert_eq!(before, sites(&after, "@key("));
}

#[test]
fn mapped_sites_are_constants_and_not_specializations() {
    let code = format!(
        r#"
        comptime fn order(module:u64, caller:u64, callee:u64, ordinal:u32)->u64 {{
            u64(ordinal) + 1u64
        }}
        #[caller_site(order)]
        fn record<T>(value:T)->u64 {{ caller_site() }}
        fn main()->i32 {{ {} 0 }}
    "#,
        "record(42);\n".repeat(1000)
    );
    let output = ir(&code).unwrap();
    assert_eq!(output.matches("define internal i64 @record.").count(), 1);
    assert!(!output.contains("call i64 @order("));
    assert_eq!(sites(&output, "@record."), (1..=1000).collect::<Vec<_>>());
}

#[test]
fn modules_methods_and_closures_have_stable_distinct_sites() {
    let base = std::env::temp_dir().join(format!("dx-site-{}", std::process::id()));
    let build = |dir: &str, reverse: bool| {
        let root = base.join(dir);
        fs::create_dir_all(&root).unwrap();
        fs::write(root.join("deox.toml"), "").unwrap();
        fs::write(
            root.join("api.dx"),
            r#"
            pub struct Ui {}
            impl Ui {
                #[caller_site] pub fn label(&self)->u64 { caller_site() }
            }
            #[trailing] pub fn group(body:impl Fn()) { body() }
        "#,
        )
        .unwrap();
        for name in ["a", "b"] {
            fs::write(
                root.join(format!("{name}.dx")),
                r#"
                import app::api;
                pub fn draw(ui:&api::Ui) {
                    api::group() [ui] || { ui.label(); }
                    api::group() [ui] || { ui.label(); }
                }
            "#,
            )
            .unwrap();
        }
        let imports = if reverse {
            "import app::b; import app::a; import app::api as gui; struct Extra {}"
        } else {
            "import app::api as gui; import app::a; import app::b;"
        };
        let code =
            format!("{imports}\nfn main()->i32{{let u=gui::Ui();a::draw(&u);b::draw(&u);42}}");
        let ir = Sources::configured(root.join("main.dx").to_str().unwrap(), &code, true, false)
            .unwrap()
            .llvm_ir(&mut Timer::new(false), false)
            .unwrap();
        sites(&ir, ".label(")
    };
    let a = build("original", false);
    let b = build("moved", true);
    fs::remove_dir_all(base).unwrap();
    assert_eq!(a.iter().collect::<HashSet<_>>().len(), 4);
    assert_eq!(a, b);
}

#[test]
fn scoped_components_dispatch_by_trait_and_restore_after_early_exit() {
    let src = r#"
        import std::component;
        import std::core;
        struct Context { active:u64, entered:i32, restored:i32 }
        impl component::ComponentScope for Context {
            fn enter_component(&mut self, site:u64)->u64 {
                let saved=self.active;
                self.active=site;
                self.entered+=1;
                saved
            }
            fn leave_component(&mut self, saved:u64) {
                self.active=saved;
                self.restored+=1;
            }
        }
        impl Context {
            fn enter_component(&mut self, site:u64)->u64 {assert(false); 0}
            #[component]
            fn child(&mut self, quit:bool)->core::Option<u64> {
                if quit { return core::Option::None(); }
                let x=core::Option::Some(7)?;
                assert(x==7 && self.active==caller_site());
                core::Option::Some(self.active)
            }
        }
        #[component]
        fn propagate(ctx:&mut Context)->core::Option<u64> {
            let value=ctx.child(true)?;
            core::Option::Some(value)
        }
        #[component]
        fn nested<T:component::ComponentScope>(ctx:&mut T)->u64 { caller_site() }
        struct Badge { value:i32 }
        impl Badge {
            #[component]
            fn show(self, ctx:&mut Context)->u64 {
                assert(self.value==8 && ctx.active==caller_site());
                ctx.active
            }
            #[component]
            fn inspect(&self, ctx:&mut Context)->u64 {
                assert(self.value==9 && ctx.active==caller_site());
                ctx.active
            }
        }
        #[caller_site]
        comptime fn id()->u64 { caller_site() }
        fn main()->i32 {
            assert(comptime { id() }!=comptime { id() });
            let mut ctx=Context(7,0,0);
            propagate(&mut ctx);
            assert(ctx.active==7 && ctx.restored==2);
            ctx.child(false);
            let a=nested(&mut ctx);
            let b=nested(&mut ctx);
            assert(a!=b && ctx.active==7 && ctx.entered==5 && ctx.restored==5);
            let x=Badge(8).show(&mut ctx);
            let y=Badge(8).show(&mut ctx);
            let z=Badge(9).inspect(&mut ctx);
            assert(x!=y && y!=z && ctx.active==7 && ctx.entered==8 && ctx.restored==8);
            42
        }
    "#;
    let dir = std::env::temp_dir().join(format!("dx-scope-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let input = dir.join("component.dx");
    let exe = dir.join("component");
    fs::write(&input, src).unwrap();
    for opt in ["-O0", "-O2"] {
        let output = Command::new(env!("CARGO_BIN_EXE_deox"))
            .arg("build")
            .arg(&input)
            .args([opt, "-o"])
            .arg(&exe)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(Command::new(&exe).status().unwrap().code(), Some(42));
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn diagnoses_wrong_site_signatures_and_missing_protocols() {
    for (code, expected) in [
        ("fn bad()->u64{caller_site()}", "E0605"),
        ("#[caller_site] #[component] fn bad(){}", "E0605"),
        ("#[caller_site(no_mapping)] fn bad(){}", "E0605"),
        (
            "fn order()->u64{1} #[caller_site(order)] fn bad(){}",
            "E0605",
        ),
        ("#[caller_site] fn bad(){caller_site(5)}", "E0605"),
        ("#[caller_site] fn marked(){} fn bad(){marked(0)}", "E0103"),
        ("#[component] fn bad(x:i32){}", "E0605"),
        ("struct S{} impl S{#[component] fn bad(self){}}", "E0605"),
        ("#[component] fn bad(x:i32, ctx:&mut i32){}", "E0605"),
        ("#[component] fn bad(x:&mut i32){}", "ComponentScope"),
        (
            "import std::component; #[component] fn bad(x:&mut i32){}",
            "ComponentScope",
        ),
        (
            "trait T{fn f(&self);} struct S{} impl T for S { #[caller_site] fn f(&self){} }",
            "E0605",
        ),
        (
            "trait Key{} fn read(x:impl Key){} fn bad(){read(1)}",
            "E0402",
        ),
        (
            "trait Key{} impl Key for i32{} fn read(x:impl Key){} fn bad(){read::<i32>(1)}",
            "E0401",
        ),
    ] {
        let err = ir(&format!("{code}\nfn main()->i32{{0}}")).unwrap_err();
        assert!(err.contains(expected), "{code} -> {err}");
    }
}

#[test]
fn diamond_imports_do_not_depend_on_the_first_path_to_a_package() {
    let root = std::env::temp_dir().join(format!("dx-site-graph-{}", std::process::id()));
    for name in ["a", "b", "ui"] {
        fs::create_dir_all(root.join(name)).unwrap();
    }
    fs::write(
        root.join("deox.toml"),
        "[dependencies]\na={path='a'}\nb={path='b'}\n",
    )
    .unwrap();
    for name in ["a", "b"] {
        fs::write(
            root.join(name).join("deox.toml"),
            "[dependencies]\nui={path='../ui'}\n",
        )
        .unwrap();
        fs::write(
            root.join(name).join("lib.dx"),
            "import ui; pub fn paint()->u64 {ui::label()}",
        )
        .unwrap();
    }
    fs::write(root.join("ui/deox.toml"), "").unwrap();
    fs::write(
        root.join("ui/lib.dx"),
        "#[caller_site] pub fn label()->u64 {caller_site()}",
    )
    .unwrap();
    let draw = |imports: &str| {
        let code = format!("{imports} fn main()->i32{{ assert(a::paint()!=b::paint()); 0 }}");
        let output = compile(
            &code,
            root.join("main.dx").to_str().unwrap(),
            false,
            &mut Timer::new(false),
        )
        .unwrap();
        let mut ids = sites(&output, "$label(");
        ids.sort();
        ids
    };
    let first = draw("import a; import b;");
    let second = draw("import b; import a;");
    fs::remove_dir_all(root).unwrap();
    assert_eq!(first.len(), 2);
    assert_ne!(first[0], first[1]);
    assert_eq!(first, second);
}

#[test]
fn trait_methods_named_alike_do_not_share_a_site() {
    let root = std::env::temp_dir().join(format!("dx-site-trait-{}", std::process::id()));
    fs::create_dir_all(&root).unwrap();
    fs::write(root.join("deox.toml"), "").unwrap();
    for name in ["a", "b"] {
        fs::write(
            root.join(format!("{name}.dx")),
            "pub trait Render {fn show(&self)->u64;}",
        )
        .unwrap();
    }
    let code = r#"
        import app::a;
        import app::b;
        struct Item {}
        #[caller_site] fn key()->u64 {caller_site()}
        impl a::Render for Item {fn show(&self)->u64 {key()}}
        impl b::Render for Item {fn show(&self)->u64 {key()}}
        fn main()->i32 {
            let item=Item();
            assert(a::Render::show(&item)!=b::Render::show(&item));
            0
        }
    "#;
    let out = Sources::configured(root.join("main.dx").to_str().unwrap(), code, true, false)
        .unwrap()
        .llvm_ir(&mut Timer::new(false), false)
        .unwrap();
    fs::remove_dir_all(root).unwrap();
    let keys = sites(&out, "$key(");
    assert_eq!(keys.len(), 2);
    assert_ne!(keys[0], keys[1]);
}
