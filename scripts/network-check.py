"""Loopback-only interoperability checks. Generate a disposable private CA."""
import os
import select
import socket
import ssl
import subprocess as sp
import tempfile
from contextlib import contextmanager
from pathlib import Path

import async_http_check

sdk = Path("target/net-sdk").resolve()
exe = sdk / "protocol"
sp.run([os.getenv("CARGO", "cargo"), "build", "--locked", "--release",
        "--manifest-path", "packages/network/Cargo.toml", "--target-dir", sdk],
       env=dict(os.environ, CC="clang"), check=True)
sp.run([os.getenv("DEOX", "target/debug/deox"), "build", "tests/network.dx",
        "--std-dir", "lib", "--link", sdk / "release/libdeox_network.a",
        "-o", exe], check=True)


def number(n):
    return n.to_bytes(2, "big")


def blob(path):
    data = path.read_bytes()
    return number(len(data)) + data


@contextmanager
def process(data):
    with sp.Popen([exe], stdin=sp.PIPE, stdout=sp.PIPE) as p:
        try:
            p.stdin.write(data)
            p.stdin.close()
            yield p.stdout
            status = p.wait(timeout=5)
            assert status == 0, (data[0], status)
        finally:
            if p.poll() is None:
                p.kill()


@contextmanager
def server(data):
    with process(data) as out:
        assert select.select([out], [], [], 5)[0], "no listening port"
        yield int(out.readline())


with tempfile.TemporaryDirectory() as tmp:
    def openssl(cmd):
        sp.run(["openssl", *cmd.split()], cwd=tmp, check=True, stderr=sp.PIPE)

    d = Path(tmp)
    openssl("req -x509 -newkey ec -pkeyopt ec_paramgen_curve:P-256 -nodes "
            "-keyout ca.key -out ca.pem -days 1 -subj /CN=TestCA "
            "-addext basicConstraints=critical,CA:TRUE -addext keyUsage=critical,keyCertSign,cRLSign")
    openssl("req -new -newkey ec -pkeyopt ec_paramgen_curve:P-256 -nodes "
            "-keyout key.pem -out req -subj /CN=localhost")
    (d / "ext").write_text("subjectAltName=DNS:localhost\nbasicConstraints=CA:FALSE\n")
    openssl("x509 -req -in req -CA ca.pem -CAkey ca.key -CAcreateserial "
            "-days 1 -extfile ext -out cert.pem")
    for name in ("ca", "cert"):
        openssl(f"x509 -in {name}.pem -outform DER -out {name}.der")
    openssl("pkcs8 -topk8 -nocrypt -in key.pem -outform DER -out key.der")
    ctx = ssl.create_default_context(cafile=str(d / "ca.pem"))
    with (
        server(b"\x01" + blob(d / "cert.der") + blob(d / "key.der")) as port,
        socket.create_connection(("127.0.0.1", port), timeout=5) as tcp,
        ctx.wrap_socket(tcp, server_hostname="localhost") as stream,
    ):
        stream.sendall(b"GET /ok HTTP/1.1\r\nHost: localhost\r\n\r\n")
        response = stream.makefile("rb").read()
        assert response.startswith(b"HTTP/1.1 200 ") and response.endswith(b"\r\n\r\n/ok")

    ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    ctx.load_cert_chain(d / "cert.pem", d / "key.pem")
    with socket.create_server(("127.0.0.1", 0)) as listener:
        listener.settimeout(5)
        port = listener.getsockname()[1]
        with process(bytes([9]) + number(port)):
            tcp, _ = listener.accept()
            with tcp:
                tcp.settimeout(5)
                req = tcp.makefile("rb")
                assert req.readline() == b"GET /plain HTTP/1.1\r\n"
                assert req.readline() == f"Host: 127.0.0.1:{port}\r\n".encode()
                while req.readline() not in (b"", b"\r\n"):
                    pass
                tcp.sendall(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n2\r\nok\r\n0\r\n\r\n")
        print("HTTP GET and chunked response passed")
        for mode in (4, 5, 6):
            with process(bytes([mode]) + number(listener.getsockname()[1]) + blob(d / "ca.der")):
                tcp, _ = listener.accept()
                tcp.settimeout(5)
                try:
                    stream = ctx.wrap_socket(tcp, server_side=True)
                except ssl.SSLError:
                    if mode == 4:
                        raise
                    continue
                with stream:
                    assert mode == 4
                    request = stream.makefile("rb")
                    assert request.readline() == b"GET /ok HTTP/1.1\r\n"
                    while request.readline() not in (b"", b"\r\n"):
                        pass
                    stream.sendall(b"HTTP/1.1 200 OK\r\nContent-Length: 3\r\n\r\n/ok")
    print("TLS client/server, hostname and trust rejection passed")
    with (
        server(bytes([7]) + blob(d / "cert.der") + blob(d / "key.der")) as port,
        process(bytes([8]) + number(port) + blob(d / "ca.der")),
    ):
        pass
    print("WSS private CA and bidirectional messages passed")
    for release in (False, True):
        async_http_check.check(async_http_check.build(sdk, release), ctx, d / "ca.der")

with server(b"\x02") as port, process(b"\x03" + number(port)):
    pass
print("WebSocket text, binary and close passed")
