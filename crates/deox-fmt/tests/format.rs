use deox_fmt::format;
use std::{fs, path::Path};

#[test]
fn operators_and_generics() {
    let src = "fn f(){let x:Vec<Vec<u8>>=make::<Vec<u8>>();a& &b;a&&b;c<<2;d>>=2;x>=1;}";
    assert_eq!(
        format(src).unwrap(),
        "fn f() {\n    let x: Vec<Vec<u8>> = make::<Vec<u8>>();\n    a & &b;\n    a && b;\n    c << 2;\n    d >>= 2;\n    x >= 1;\n}\n"
    );
    assert!(format("fn x(]").is_err());
    assert!(format("let x=\"").is_err());
}

#[test]
fn wraps_long_calls() {
    let name = "x".repeat(50);
    assert_eq!(
        format(&format!("call({name},{name});")).unwrap(),
        format!("call(\n    {name},\n    {name}\n);\n")
    );
}

#[test]
fn repository_sources_are_idempotent() {
    fn walk(dir: &Path) {
        for entry in fs::read_dir(dir).unwrap() {
            let entry = entry.unwrap();
            let path = entry.path();
            if entry.file_type().unwrap().is_dir() {
                if !matches!(entry.file_name().to_str(), Some("target" | "vendor"))
                    && !entry.file_name().to_string_lossy().starts_with('.')
                {
                    walk(&path);
                }
            } else if path.extension().is_some_and(|e| e == "dx") {
                let src = fs::read_to_string(&path).unwrap();
                let first = format(&src).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
                assert_eq!(format(&first).unwrap(), first, "{}", path.display());
            }
        }
    }
    for name in ["lib", "examples", "tests/run", "tests/std"] {
        walk(
            &Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../..")
                .join(name),
        );
    }
}

#[test]
fn constants_and_verbatim_tabs() {
    let src = "if N<10&&N>=1{log(\"a\tb\"); // x\ty\n}";
    assert_eq!(
        format(src).unwrap(),
        "if N < 10 && N >= 1 {\n    log(\"a\tb\"); // x\ty\n}\n"
    );
    assert_eq!(format("A<B>=C").unwrap(), "A < B >= C\n");
}
