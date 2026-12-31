"""Prepare a local release from one committed source snapshot."""

import hashlib
import json
import os
import shutil
import subprocess as sp
import sys
import tarfile
import tempfile
from pathlib import Path

from package import ARCHIVE, HOST, OUT, ROOT, VERSION, check_digest
from versions import check_versions


def output(*args):
    return sp.check_output(args, cwd=ROOT, text=True).strip()


def checksum(file):
    with file.open("rb") as data:
        return hashlib.file_digest(data, "sha256").hexdigest()


def build(source):
    # Use the active Pixi toolchain. Keep workspace outputs and incremental
    # data inside the extracted source tree, away from the developer build.
    env = dict(os.environ)
    for key in ("CARGO_TARGET_DIR", "DEOX", "DEOX_DIST"):
        env.pop(key, None)
    env["PWD"] = str(source)
    env["DEOX_HOME"] = str(source.parent / "home")
    if shutil.which("rustup"):
        # Avoid a local Cargo wrapper redirecting target/ to an existing build.
        cargo = Path(output("rustup", "which", "cargo"))
        env["PATH"] = os.pathsep.join([str(cargo.parent), env["PATH"]])
    for command in (
        ["cargo", "build", "--workspace", "--locked"],
        ["cargo", "test", "--workspace", "--all-features", "--locked"],
        ["bash", "scripts/verify.sh"],
        ["bash", "scripts/std-check.sh"],
        [sys.executable, "-B", "scripts/dist/package.py"],
    ):
        print("+", *command, flush=True)
        sp.run(command, cwd=source, env=env, check=True)
    archive = source / "target/dist" / ARCHIVE
    check_digest(archive)
    return archive


def main():
    if sp.run(["git", "diff", "--quiet", "HEAD", "--"], cwd=ROOT, check=False).returncode:
        sys.exit("Commit tracked changes before preparing the release. Only HEAD is packaged.")
    check_versions()
    revision = output("git", "rev-parse", "HEAD")
    print(f"Preparing Deox {VERSION} from {revision}", flush=True)
    dest = OUT / f"v{VERSION}"
    OUT.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=OUT) as stage, tempfile.TemporaryDirectory() as tmp:
        stage = Path(stage)
        source = stage / f"deox-{VERSION}-src.tar.gz"
        prefix = f"deox-{VERSION}"
        sp.run(
            ["git", "archive", "--format=tar.gz", f"--prefix={prefix}/", "-o", source, revision],
            cwd=ROOT,
            check=True,
        )
        with tarfile.open(source) as tar:
            tar.extractall(tmp, filter="data")
        binary = stage / ARCHIVE
        shutil.copyfile(build(Path(tmp) / prefix), binary)
        digests = {}
        for file in (source, binary):
            digest = checksum(file)
            file.with_suffix(".gz.sha256").write_text(f"{digest}  {file.name}\n")
            digests[file.name] = check_digest(file)

        manifest = stage / "release.json"
        manifest.write_text(
            json.dumps(
                {
                    "version": VERSION,
                    "revision": revision,
                    "host": HOST,
                    "sha256": digests,
                    "tools": {
                        "llvm": output("llvm-config", "--version"),
                        "clang": output("clang", "--version").splitlines()[0],
                        "zig": output("zig", "version"),
                        "rustc": output("rustc", "--version"),
                        "anvix": output("anvix", "--version"),
                    },
                },
                indent=2,
            )
            + "\n"
        )
        sums = stage / "SHA256SUMS"
        sums.write_text("".join(f"{checksum(p)}  {p.name}\n" for p in sorted(stage.iterdir())))
        sp.run(["sha256sum", "-c", sums.name], cwd=stage, check=True)
        dest.mkdir(exist_ok=True)
        for path in sorted(stage.iterdir(), key=lambda p: p == sums):
            path.replace(dest / path.name)
        sp.run(["sha256sum", "-c", sums.name], cwd=dest, check=True)
    print(f"Verified local release {revision} in {dest}")


if __name__ == "__main__":
    main()
