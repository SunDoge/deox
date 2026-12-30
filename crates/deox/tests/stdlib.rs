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
