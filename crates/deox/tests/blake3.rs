use std::{fmt::Write, fs, process::Command};

// Upstream v1.8.9 vectors under CC0, plus deterministic binary inputs and
// random-access XOF comparisons against the compiler's Rust dependency.
#[test]
fn scalar_blake3_matches_upstream_and_rust() {
    let vectors: serde_json::Value =
        serde_json::from_str(include_str!("../../../tests/blake3/test_vectors.json")).unwrap();
    let cases = vectors["cases"].as_array().unwrap();
    let dir = std::env::temp_dir().join(format!("deox-blake3-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let mut src = String::from(include_str!("../../../tests/blake3/oracle.dx"));
    src.push_str("\nfn main()->i32 {\n");
    let mut expected = Vec::new();
    let key = vectors["key"]
        .as_str()
        .unwrap()
        .as_bytes()
        .try_into()
        .unwrap();
    let context = vectors["context_string"].as_str().unwrap();
    let extra = [
        17, 55, 64, 256, 1023, 1024, 1025, 2047, 3071, 4095, 8191, 12289, 65535, 100003,
    ];
    for (i, len) in cases
        .iter()
        .map(|c| c["input_len"].as_u64().unwrap() as usize)
        .chain(extra)
        .enumerate()
    {
        let seed = if i < cases.len() { 0 } else { i as u32 };
        let stride = [1, 63, 64, 65, 1024, 1025, 5000, 102400][i % 8];
        writeln!(src, "run_case({len},{seed},{stride});").unwrap();
        let mut x = seed;
        let input = (0..len)
            .map(|j| {
                x = x.wrapping_mul(1664525).wrapping_add(1013904223);
                if seed == 0 {
                    (j % 251) as u8
                } else {
                    (x >> 24) as u8
                }
            })
            .collect::<Vec<_>>();
        for (mode, mut h) in [
            ("hash", blake3::Hasher::new()),
            ("keyed_hash", blake3::Hasher::new_keyed(key)),
            ("derive_key", blake3::Hasher::new_derive_key(context)),
        ] {
            let mut reader = h.update(&input).finalize_xof();
            let mut bytes = [0; 196];
            reader.fill(&mut bytes[..131]);
            if let Some(case) = cases.get(i) {
                let hex = case[mode].as_str().unwrap();
                assert_eq!(hex.len(), 262);
                for (j, b) in bytes[..131].iter().enumerate() {
                    assert_eq!(*b, u8::from_str_radix(&hex[2 * j..2 * j + 2], 16).unwrap());
                }
            }
            reader.set_position(0x40_0000_0001);
            reader.fill(&mut bytes[131..]);
            expected.push((len, mode, bytes));
        }
    }
    src.push_str("0\n}\n");
    let input = dir.join("main.dx");
    fs::write(&input, src).unwrap();
    let exe = dir.join("oracle");
    for opt in ["-O0", "-O2"] {
        assert!(
            Command::new(env!("CARGO_BIN_EXE_deox"))
                .arg("build")
                .arg(&input)
                .args([opt, "-o"])
                .arg(&exe)
                .status()
                .unwrap()
                .success()
        );
        let out = Command::new(&exe).output().unwrap();
        assert!(out.status.success(), "{opt}: {:?}", out.status);
        assert_eq!(out.stdout.len(), expected.len() * 196);
        for ((len, mode, bytes), actual) in expected.iter().zip(out.stdout.chunks_exact(196)) {
            assert_eq!(actual, bytes, "{opt}, {mode}, {len} bytes");
        }
    }
    fs::remove_dir_all(dir).unwrap();
}
