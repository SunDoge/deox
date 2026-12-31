"""Build, launch and verify the Deox + Plico Relay desktop application."""

import argparse
import os
import shutil
import subprocess
import tempfile
from pathlib import Path

import plico_native as native
from plico import prepare
from plico_native import CARGO, ROOT


def preview(app, target, cargo, source):
    """Only the generated ABI and platform sources invalidate the Rust host."""
    out = target / "preview"
    binary = out / "relay"
    host = out / "librelay_host.so"
    bindings = out / "bindings.rs"
    host_stamp = out / "host.json"
    link_stamp = out / "link.json"
    checkout = (ROOT / "target/plico/checkout").resolve()
    with native.locked(out), tempfile.TemporaryDirectory(dir=out) as tmp:
        work = Path(tmp)
        archive = work / "relay.a"
        generated = work / "bindings.rs"
        subprocess.run(
            [
                os.environ["DEOX"],
                "build",
                source,
                "--emit",
                "staticlib",
                "--rust-bindings",
                generated,
                "-O0",
                "--profile",
                "debug",
                "-o",
                archive,
            ],
            check=True,
        )
        abi = generated.read_bytes()
        if not bindings.exists() or bindings.read_bytes() != abi:
            generated.replace(bindings)
        key = native.digest(
            native.rust_key("relay"),
            checkout,
            abi,
            Path(__file__).read_bytes(),
            *(
                f"{k}={v}"
                for k, v in sorted(os.environ.items())
                if k.startswith("CARGO_PROFILE_DEV_")
            ),
        )
        if not native.fresh(host_stamp, host, key):
            subprocess.run(
                [CARGO, "build", *cargo, "--lib", "--features", "preview"],
                env=dict(os.environ, RELAY_BINDINGS=str(bindings)),
                check=True,
            )
            product = target / "debug/librelay_host.so"
            paths = native.dependencies(product.with_suffix(".d"))
            paths.extend(
                [
                    app / "Cargo.lock",
                    app / "Cargo.toml",
                    ROOT / "Cargo.toml",
                    checkout / "Cargo.toml",
                    ROOT / "packages/network/Cargo.toml",
                    ROOT / "crates/deox-async/Cargo.toml",
                ]
            )
            paths.extend(checkout.glob("crates/*/Cargo.toml"))
            native.publish(product, host)
            native.remember(host_stamp, host, key, paths)
        # Link only the tiny entry and Deox archive. An unchanged build
        # validates the host and link inputs without starting a linker.
        cc = shutil.which("cc")
        linker = shutil.which("ld.lld")
        if not cc or not linker:
            raise SystemExit("Relay preview requires cc and ld.lld")
        entry_src = app / "src/entry.c"
        entry = out / "entry.o"
        entry_stamp = out / "entry.json"
        if not native.fresh(entry_stamp, entry, cc):
            subprocess.run([cc, "-c", entry_src, "-o", work / "entry.o"], check=True)
            (work / "entry.o").replace(entry)
            native.remember(entry_stamp, entry, cc, [cc, entry_src])
        link_key = native.digest(
            key, source.resolve(), cc, linker, archive.read_bytes()
        )
        if not native.fresh(link_stamp, binary, link_key):
            subprocess.run(
                [
                    cc,
                    "-fuse-ld=lld",
                    entry,
                    "-Wl,--whole-archive",
                    archive,
                    "-Wl,--no-whole-archive",
                    "-L",
                    out,
                    "-lrelay_host",
                    "-Wl,-rpath,$ORIGIN",
                    "-o",
                    work / "relay",
                ],
                check=True,
            )
            (work / "relay").replace(binary)
            native.remember(
                link_stamp,
                binary,
                link_key,
                [entry, host, cc, linker],
            )
    return binary


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--release", action="store_true")
    parser.add_argument(
        "--capture", type=Path, help="Render an isolated offline preview"
    )
    parser.add_argument(
        "--check", action="store_true", help="Run loopback and storage tests"
    )
    parser.add_argument("--build-only", action="store_true")
    parser.add_argument(
        "--source", type=Path, help="Alternate Deox entry for a Debug build"
    )
    args = parser.parse_args()
    if args.source and (args.release or args.check):
        parser.error("--source requires Debug and cannot be combined with --check")
    prepare()
    target = ROOT / "target/relay"
    app = ROOT / "examples/relay"
    binary = target / ("release" if args.release else "debug") / "relay"
    cargo = ["--locked", "--manifest-path", app / "Cargo.toml", "--target-dir", target]
    if args.release:
        cargo.append("--release")
    if args.check:
        subprocess.run(
            [
                os.environ["DEOX"],
                "check",
                app / "src/main.dx",
                "--all",
                "--strict",
                "--borrow",
            ],
            check=True,
        )
        subprocess.run([CARGO, "test", *cargo], check=True)
    if args.release:
        subprocess.run([CARGO, "build", *cargo, "--bin", "relay"], check=True)
    else:
        binary = preview(app, target, cargo, args.source or app / "src/main.dx")
    if args.build_only:
        print(binary)
    elif args.capture or args.check:
        capture = args.capture or target / "relay.png"
        capture.parent.mkdir(parents=True, exist_ok=True)
        with tempfile.TemporaryDirectory() as tmp:
            env = dict(
                os.environ,
                RELAY_FILE=str(Path(tmp) / "requests.json"),
                RELAY_CAPTURE=str(capture),
            )
            subprocess.run([binary], env=env, check=True, timeout=30)
        print(capture)
    else:
        os.execv(binary, [str(binary)])


if __name__ == "__main__":
    main()
