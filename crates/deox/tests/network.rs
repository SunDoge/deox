#![cfg(target_os = "linux")]

use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
    net::{Ipv4Addr, Shutdown, TcpStream},
    path::Path,
    process::{Command, Stdio},
    time::Duration,
};

const ROOT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");

#[test]
fn bundled_network_suite() {
    // Bound the entire process, including a regression that blocks in accept.
    let result = Command::new("timeout")
        .current_dir(ROOT)
        .args([
            "20",
            env!("CARGO_BIN_EXE_deox"),
            "test",
            "tests/std/net.dx",
            "--no-cache",
        ])
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}{}",
        String::from_utf8_lossy(&result.stdout),
        String::from_utf8_lossy(&result.stderr)
    );
}

fn exchange(exe: &Path, size: usize) {
    let mut server = Command::new("timeout")
        .arg("10")
        .arg(exe)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut line = String::new();
    BufReader::new(server.stdout.take().unwrap())
        .read_line(&mut line)
        .unwrap();
    let port = line.trim().parse::<u16>().unwrap();
    assert_ne!(port, 0);
    let limit = Duration::from_secs(4);
    let mut stream =
        TcpStream::connect_timeout(&(Ipv4Addr::LOCALHOST, port).into(), limit).unwrap();
    stream.set_write_timeout(Some(limit)).unwrap();
    stream.set_read_timeout(Some(limit)).unwrap();
    let message: Vec<_> = (0..size).map(|i| i as u8).collect();
    for part in message.chunks(1023) {
        stream.write_all(part).unwrap();
    }
    stream.shutdown(Shutdown::Write).unwrap();
    let mut reply = Vec::new();
    stream.read_to_end(&mut reply).unwrap();
    let output = server.wait_with_output().unwrap();
    if size <= 65536 {
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(reply.len(), size);
        assert!(reply == message);
    } else {
        assert!(reply.is_empty());
        assert_eq!(output.status.code(), Some(1));
        assert!(String::from_utf8_lossy(&output.stderr).contains("64 KiB"));
    }
}

#[test]
fn rust_client_and_deox_server_preserve_bytes_and_enforce_limits() {
    let dir = std::env::temp_dir().join(format!("deox-net-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let exe = dir.join("echo");
    for opt in ["-O0", "-O2"] {
        assert!(
            Command::new(env!("CARGO_BIN_EXE_deox"))
                .current_dir(ROOT)
                .args(["build", "examples/net.dx", opt, "--no-cache", "-o"])
                .arg(&exe)
                .status()
                .unwrap()
                .success()
        );
        for n in [0, 65536, 65537] {
            exchange(&exe, n);
        }
    }
    fs::remove_dir_all(dir).unwrap();
}
