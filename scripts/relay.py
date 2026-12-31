"""Build, launch and verify the Deox + Plico Relay desktop application."""

import argparse
import os
import subprocess
import tempfile
from pathlib import Path

from plico import prepare
from plico_native import CARGO, ROOT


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
    args = parser.parse_args()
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
    subprocess.run([CARGO, "build", *cargo], check=True)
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
