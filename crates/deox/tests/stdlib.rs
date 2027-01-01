use std::{
    fs,
    io::Write,
    process::{Command, Stdio},
};

fn record(data: &mut Vec<u8>, bytes: &[u8]) {
    let (valid, skip) = match str::from_utf8(bytes) {
        Ok(_) => (bytes.len(), 0),
        Err(e) => (e.valid_up_to(), e.error_len().unwrap_or(0)),
    };
    data.extend([bytes.len() as u8, valid as u8, skip as u8]);
    data.extend_from_slice(bytes);
}

#[test]
fn utf8_matches_rust_and_the_string_primitive() {
    let dir = std::env::temp_dir().join(format!("dx-utf8-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let exe = dir.join("oracle");
    let source = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../tests/std/utf8_oracle.dx"
    );
    assert!(
        Command::new(env!("CARGO_BIN_EXE_deox"))
            .args(["build", source, "-O2", "-o"])
            .arg(&exe)
            .status()
            .unwrap()
            .success()
    );

    let mut data = Vec::new();
    for c in '\0'..=char::MAX {
        data.extend_from_slice(c.encode_utf8(&mut [0; 4]).as_bytes());
    }
    record(&mut data, b"");
    for i in 0..=u8::MAX {
        record(&mut data, &[i]);
        for j in 0..=u8::MAX {
            record(&mut data, &[i, j]);
        }
    }
    // Include both sides of every first-continuation restriction.
    let edge = [
        0, 0x7f, 0x80, 0x8f, 0x90, 0x9f, 0xa0, 0xbf, 0xc0, 0xc1, 0xc2, 0xdf, 0xe0, 0xe1, 0xed,
        0xef, 0xf0, 0xf3, 0xf4, 0xf5, 0xff,
    ];
    for i in edge {
        for j in edge {
            for k in edge {
                record(&mut data, &[i, j, k]);
                for l in edge {
                    record(&mut data, &[i, j, k, l]);
                }
            }
        }
    }
    let mut child = Command::new(&exe).stdin(Stdio::piped()).spawn().unwrap();
    let sent = child.stdin.take().unwrap().write_all(&data);
    let result = child.wait().unwrap();
    fs::remove_dir_all(&dir).unwrap();
    sent.unwrap();
    assert_eq!(result.code(), Some(42));
}

#[cfg(target_os = "linux")]
#[test]
fn parallel_search_matches_single_worker_and_handles_errors() {
    use std::os::unix::fs::symlink;
    let dir = std::env::temp_dir().join(format!("dx-search-{}", std::process::id()));
    let root = dir.join("input");
    fs::create_dir_all(root.join("sub dir")).unwrap();
    for i in 0..32 {
        fs::write(
            root.join(format!("sub dir/{i}.txt")),
            "none\r\nAb42 \"λ\"\r\n",
        )
        .unwrap();
    }
    fs::write(root.join("binary"), b"Ab42\0").unwrap();
    fs::write(root.join("bad"), b"Ab42\xff").unwrap();
    symlink(&root, root.join("cycle")).unwrap();
    let exe = dir.join("dxgrep");
    let source = concat!(env!("CARGO_MANIFEST_DIR"), "/../../examples/dxgrep/main.dx");
    for opt in ["-O0", "-O2"] {
        assert!(
            Command::new(env!("CARGO_BIN_EXE_deox"))
                .args(["build", source, opt, "-o"])
                .arg(&exe)
                .status()
                .unwrap()
                .success()
        );
        let run = |args: &[&str]| {
            Command::new("timeout")
                .arg("10")
                .arg(&exe)
                .args(args)
                .arg(&root)
                .output()
                .unwrap()
        };
        let mut lines = vec![];
        for jobs in ["1", "4"] {
            let out = run(&["--json", "-i", "-E", "-j", jobs, "^ab[0-9]+"]);
            assert!(out.status.success(), "{out:?}");
            let text = String::from_utf8(out.stdout).unwrap();
            let mut found: Vec<_> = text.lines().map(str::to_owned).collect();
            found.sort();
            assert_eq!(found.len(), 32);
            assert!(
                found
                    .iter()
                    .all(|s| s.ends_with(r#""line":2,"text":"Ab42 \"λ\""}"#))
            );
            if jobs == "1" {
                lines = found;
            } else {
                assert_eq!(found, lines);
            }
        }
        assert_eq!(run(&["no-hit"]).status.code(), Some(1));
        assert_eq!(run(&["-E", "["]).status.code(), Some(2));
        assert_eq!(run(&["-j", "0", "x"]).status.code(), Some(2));
        assert!(run(&["--color", "Ab42"]).stdout.starts_with(b"\x1b[35m"));
        let missing = Command::new(&exe)
            .arg("x")
            .arg(dir.join("missing"))
            .output()
            .unwrap();
        assert_eq!(missing.status.code(), Some(2));
        assert!(String::from_utf8_lossy(&missing.stderr).contains("missing"));
    }
    fs::remove_dir_all(dir).unwrap();
}

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
#[test]
fn darwin_directory_entries_and_symlinks() {
    let dir = std::env::temp_dir().join(format!("dx-dir-{}", std::process::id()));
    fs::create_dir_all(dir.join("entries")).unwrap();
    fs::write(dir.join("entries/文件.txt"), "42").unwrap();
    std::os::unix::fs::symlink("entries/文件.txt", dir.join("alias")).unwrap();
    fs::write(
        dir.join("main.dx"),
        r#"
        import std::core;
        import std::fs;
        import std::str;
        fn main()->i32 {
            let core::Result::Ok(dir) = fs::read_dir("entries") else {return 1;};
            let mut it = dir;
            let core::Result::Ok(item) = it.next() else {return 2;};
            let core::Option::Some(entry) = item else {return 3;};
            assert(str::eq(entry.name.as_bytes(), "文件.txt"));
            assert(entry.kind is fs::FileType::File);
            let core::Result::Ok(end) = it.next() else {return 4;};
            assert(end is core::Option::None);
            let core::Result::Ok(kind) = fs::file_type("alias") else {return 5;};
            assert(kind is fs::FileType::Symlink);
            0
        }
    "#,
    )
    .unwrap();
    assert!(
        Command::new(env!("CARGO_BIN_EXE_deox"))
            .current_dir(&dir)
            .args(["build", "main.dx", "-o", "app"])
            .status()
            .unwrap()
            .success()
    );
    assert!(
        Command::new(dir.join("app"))
            .current_dir(&dir)
            .status()
            .unwrap()
            .success()
    );
    fs::remove_dir_all(dir).unwrap();
}
