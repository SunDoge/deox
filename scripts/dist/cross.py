"""Build portable drivers on Linux and exercise the archive on its native host."""

import argparse
import json
import os
import subprocess as sp
import tarfile
import tempfile
from pathlib import Path

from package import ARCHIVE, HOST, OUT, TARGET, VERSION, check_digest, prepare
from release import checksum, output

TARGETS = {
    "aarch64-unknown-linux-gnu": "ELF 64-bit LSB pie executable, ARM aarch64",
    "aarch64-apple-darwin": "Mach-O 64-bit arm64 executable",
    "x86_64-apple-darwin": "Mach-O 64-bit x86_64 executable",
    "x86_64-pc-windows-gnu": "PE32+ executable",
}


def archive(target):
    return f"deox-{VERSION}-{target}.tar.gz"


def package(target):
    OUT.mkdir(exist_ok=True, parents=True)
    with tempfile.TemporaryDirectory(dir=TARGET) as temp:
        stage = Path(temp)
        prepare(stage, target)
        files = {
            name: name for name in ("README.md", "LICENSE", "CHANGELOG.md", "VERSION", "THIRD_PARTY.txt")
        }
        (stage / "REVISION").write_text(output("git", "rev-parse", "HEAD") + "\n")
        files["REVISION"] = "REVISION"
        files["examples/hello.dx"] = "hello.dx"
        for name in ("deox", "deox-bindgen"):
            if "windows" in target:
                name += ".exe"
            path = stage / name
            kind = output("file", "-b", path)
            if not kind.startswith(TARGETS[target]) or ("windows" in target and "x86-64" not in kind):
                raise SystemExit(f"Unexpected {name} format for {target}: {kind}")
            files[f"bin/{name}"] = name
        rule = {"name": "deox", "format": "tar.gz", "prefix": "deox", "files": files}
        (stage / "BUILD.ts").write_text(
            'import { archive } from "anvix/package";\narchive(' + json.dumps(rule) + ");\n"
        )
        sp.run(
            ["anvix", "package", ":deox", "--target", target, "--out-dir", stage / "out"],
            cwd=stage,
            check=True,
        )
        raw = stage / "out" / f"deox-{target}.tar.gz"
        digest = check_digest(raw)
        dest = OUT / archive(target)
        raw.replace(dest)
        dest.with_suffix(".gz.sha256").write_text(f"{digest}  {dest.name}\n")
        check_digest(dest)
        print(dest)


def smoke(target, folder):
    bundle = folder / archive(target)
    check_digest(bundle)
    with tempfile.TemporaryDirectory(prefix="deox portable ") as temp:
        with tarfile.open(bundle) as tar:
            tar.extractall(temp, filter="data")
        root = Path(temp) / "deox"
        if (root / "REVISION").read_text().strip() != output("git", "rev-parse", "HEAD"):
            raise SystemExit("Archive was built from another revision")
        suffix = ".exe" if os.name == "nt" else ""
        for name in ("deox", "deox-bindgen"):
            binary = root / "bin" / (name + suffix)
            version = sp.check_output([binary, "--version"], cwd=root, text=True).strip()
            if version != f"{name} {VERSION}":
                raise SystemExit(f"Unexpected version: {version}")
        dx = root / "bin" / ("deox" + suffix)
        src = root / "examples/hello.dx"
        sp.run([dx, "check", src, "--borrow", "--strict"], cwd=root, check=True)
        exe = root / ("hello" + suffix)
        sp.run([dx, "build", src, "--no-cache", "-o", exe], cwd=root, check=True)
        if sp.check_output([exe], cwd=root, text=True).strip() != "Hello, Deox! 42":
            raise SystemExit("Unexpected output from installed compiler")


def assemble(folder):
    # The native job already checked the source archive, tests and Linux worker.
    path = folder / "release.json"
    manifest = json.loads(path.read_text())
    if (manifest["version"], manifest["revision"], manifest["host"]) != (
        VERSION,
        output("git", "rev-parse", "HEAD"),
        HOST,
    ):
        raise SystemExit("Native release metadata mismatch")
    sums = folder / "SHA256SUMS"
    sp.run(["sha256sum", "-c", sums.name], cwd=folder, check=True)
    names = {ARCHIVE, archive("src"), *(archive(t) for t in TARGETS)}
    expected = names | {n + ".sha256" for n in names} | {sums.name, path.name}
    if {p.name for p in folder.iterdir()} != expected:
        raise SystemExit("Missing or unexpected release assets")
    manifest["sha256"] = {name: check_digest(folder / name) for name in sorted(names)}
    for target in TARGETS:
        with tarfile.open(folder / archive(target)) as tar:
            for key, expected_value in (("VERSION", VERSION), ("REVISION", manifest["revision"])):
                if tar.extractfile(f"deox/{key}").read().decode().strip() != expected_value:
                    raise SystemExit(f"{target} has a different {key}")
    manifest["hosts"] = [HOST, *TARGETS]
    path.write_text(json.dumps(manifest, indent=2) + "\n")
    sums.write_text("".join(f"{checksum(p)}  {p.name}\n" for p in sorted(folder.iterdir()) if p != sums))
    sp.run(["sha256sum", "-c", sums.name], cwd=folder, check=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="command", required=True)
    commands.add_parser("package").add_argument("target", choices=TARGETS)
    test = commands.add_parser("smoke")
    test.add_argument("target", choices=TARGETS)
    test.add_argument("folder", type=Path)
    commands.add_parser("assemble").add_argument("folder", type=Path)
    args = parser.parse_args()
    if args.command == "package":
        package(args.target)
    elif args.command == "smoke":
        smoke(args.target, args.folder)
    else:
        assemble(args.folder)
