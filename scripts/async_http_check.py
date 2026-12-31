"""HTTP client tests with a Python peer on ephemeral loopback ports."""

import os
import socket
import ssl
import subprocess as sp
from contextlib import contextmanager
from pathlib import Path


def build(sdk, release):
    args = [
        os.getenv("CARGO", "cargo"),
        "build",
        "--locked",
        "--manifest-path",
        "examples/async-http/Cargo.toml",
        "--target-dir",
        sdk,
    ]
    if release:
        args.append("--release")
    deox = Path(os.getenv("DEOX", "target/debug/deox")).resolve()
    sp.run(args, env=dict(os.environ, CC="clang", DEOX=str(deox)), check=True)
    return sdk / ("release" if release else "debug") / "async-http"


@contextmanager
def run(exe, listener, mode, expected, ca):
    with sp.Popen(
        [exe, str(listener.getsockname()[1]), str(mode), ca],
        stdout=sp.PIPE,
        stdin=sp.PIPE,
    ) as task:
        try:
            if mode == 7:
                yield None
            else:
                conn, _ = listener.accept()
                with conn:
                    conn.settimeout(4)
                    yield conn
            out, _ = task.communicate(input=b"\n", timeout=6)
            assert task.returncode == 0 and out.strip() == str(expected).encode(), (
                mode,
                out,
            )
        finally:
            if task.poll() is None:
                task.kill()


def request(f, method=b"GET"):
    assert f.readline() == method + b" /test HTTP/1.1\r\n"
    fields = {}
    while (row := f.readline()) != b"\r\n":
        key, value = row.split(b":", 1)
        fields[key.lower()] = value.strip()
    return fields, f.read(int(fields.get(b"content-length", 0)))


def check(exe, tls, ca):
    ok = b"HTTP/1.1 200 OK\r\nX-Test: one\r\nContent-Length: 2\r\n\r\nok"
    chunked = b"HTTP/1.1 409 Conflict\r\nTransfer-Encoding: chunked\r\n\r\n"
    with socket.create_server(("127.0.0.1", 0)) as listener:
        listener.settimeout(5)
        # Three requests on one TCP connection, including a streamed 4xx.
        with run(exe, listener, 0, 409, ca) as c, c.makefile("rb") as f:
            request(f)
            c.sendall(ok)
            assert request(f, b"POST")[1] == b"a\0b"
            c.sendall(b"HTTP/1.1 201 Created\r\nContent-Length: 3\r\n\r\na\0b")
            headers, data = request(f, b"PATCH")
            assert headers[b"x-name"] == b"deox" and data == b"hi"
            c.sendall(chunked + b"3\r\nabc\r\n3\r\ndef\r\n0\r\n\r\n")
        # Disabling the idle pool must force a second TCP connection.
        with run(exe, listener, 12, 400, ca) as c:
            request(c.makefile("rb"))
            c.sendall(ok)
            assert c.recv(1) == b""
            other, _ = listener.accept()
            with other:
                other.settimeout(4)
                request(other.makefile("rb"))
                other.sendall(ok)
        # The connect timeout covers the TLS handshake and expires
        # independently of the much longer overall request deadline.
        with run(exe, listener, 13, -2, ca) as c:
            c.settimeout(2)
            assert c.recv(1)
            while c.recv(4096):
                pass
        for mode in (1, 2, 3):
            with run(exe, listener, mode, 200 if mode == 1 else -4, ca) as c:
                try:
                    stream = tls.wrap_socket(c, server_side=True)
                except ssl.SSLError:
                    if mode == 1:
                        raise
                    continue
                with stream:
                    assert mode == 1
                    request(stream.makefile("rb"))
                    stream.sendall(ok)
        for data in (
            b"HTTP/1.1 200 OK\r\nContent-Length: 65\r\n\r\n",
            chunked
            + b"20\r\n"
            + b"x" * 32
            + b"\r\n21\r\n"
            + b"x" * 33
            + b"\r\n0\r\n\r\n",
        ):
            with run(exe, listener, 5, -6, ca) as c:
                request(c.makefile("rb"))
                c.sendall(data)
        # The TLS peer accepts TCP but never completes the handshake.
        with run(exe, listener, 9, -2, ca) as c:
            assert c.recv(1)
            while c.recv(4096):
                pass
        # Neither request gets a response until both have arrived.
        with run(exe, listener, 10, 400, ca) as c:
            request(c.makefile("rb"))
            other, _ = listener.accept()
            with other:
                other.settimeout(4)
                request(other.makefile("rb"))
                other.sendall(ok)
                c.sendall(ok)
        # One client races two downloads. Leave the first body pending.
        # The host stays alive until the losing connection reaches EOF.
        with run(exe, listener, 11, 200, ca) as c:
            other, _ = listener.accept()
            with other:
                other.settimeout(4)
                paths = set()
                for peer in (c, other):
                    with peer.makefile("rb") as f:
                        paths.add(f.readline().split()[1])
                        while f.readline() not in (b"", b"\r\n"):
                            pass
                assert paths == {b"/test", b"/backup"}
                c.sendall(chunked + b"2\r\nok\r\n")
                other.sendall(ok)
                assert c.recv(1) == b""
        for mode in (4, 6):
            with run(exe, listener, mode, -2 if mode == 4 else "cancelled", ca) as c:
                request(c.makefile("rb"))
                c.sendall(chunked + b"2\r\nok\r\n")
                assert c.recv(1) == b""
        with run(exe, listener, 7, 1, ca):
            pass
        with run(exe, listener, 8, -5, ca) as c:
            request(c.makefile("rb"))
            c.sendall(b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nx")
    print(
        f"{exe.parent.name}: async HTTP pooling, streaming, AWS-LC TLS, limits, timeout and cancellation passed"
    )
