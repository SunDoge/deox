"""Build a local Deox distribution, archive with Anvix and test after moving it."""
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess as sp
import sys
import tarfile
import tempfile
import tomllib

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
TARGET = ROOT / "target"
OUT = TARGET / "dist"
HOST = "x86_64-unknown-linux-gnu"
RUNTIME = ("wasm-runtime.o", "crt1-command.o", "libc.a", "libzigc.a", "libcompiler_rt.a")


def notices(crates, out):
    seen = set()

    def add(label, path):
        data = path.read_text(errors="replace")
        if data not in seen:
            out.write(f"\n--- {label} / {path.name} ---\n{data}\n")
            seen.add(data)

    conda = Path(os.environ["CONDA_PREFIX"]) / "conda-meta"
    for name in ("llvmdev", "lld", "zig"):
        record, = conda.glob(f"{name}-[0-9]*.json")
        meta = json.loads(record.read_text())
        folder = Path(meta["link"]["source"]) / "info/licenses"
        files = sorted(f for f in folder.rglob("*") if f.is_file())
        if not files:
            sys.exit(f"Missing Pixi licenses for {name} at {folder}. Restore its package cache.")
        out.write(f"{name} {meta['version']} {meta['license']}\n")
        for file in files:
            add(name, file)
    # The usage crates ship NOTICE.md and refer to the workspace's MIT file.
    # From jdx/usage at 2e743664aec23f6a2032d266a1d4fcc861e9b818.
    add("usage", HERE / "usage-LICENSE")
    for manifest in sorted(crates, key=lambda p: p.parent.name):
        pkg = tomllib.loads(manifest.read_text())["package"]
        out.write(f"{pkg['name']} {pkg['version']} {pkg.get('license', '')}\n")
        for file in sorted(manifest.parent.iterdir()):
            if file.is_file() and file.name.upper().startswith(("LICENSE", "NOTICE", "COPYING")):
                add(pkg["name"], file)


def prepare(stage):
    build = sp.check_output(
        ["cargo", "build", "--locked", "--release", "-p", "deox", "-p", "deox-bindgen",
         "--target-dir", TARGET / "dist-build", "--message-format=json-render-diagnostics"],
        cwd=ROOT, env=dict(os.environ, DEOX_DIST="1"), text=True)
    crates = set()
    workers = None
    for msg in map(json.loads, build.splitlines()):
        if msg["reason"] == "compiler-artifact":
            if msg["executable"]:
                sp.run(["llvm-strip", "--strip-unneeded", msg["executable"],
                        "-o", stage / msg["target"]["name"]], check=True)
            if msg["package_id"].startswith("registry+"):
                crates.add(Path(msg["manifest_path"]))
        if msg["reason"] == "build-script-executed":
            env = dict(msg["env"])
            if (env.get("DEOX_DEBUG_WORKER") == "deox-llc" and
                    env.get("DEOX_WASM_WORKER") == "deox-wasm" and
                    env.get("DEOX_WASI_RUNTIME") == "1"):
                workers = Path(msg["out_dir"])
    if workers is None:
        sys.exit("Missing distribution workers or WASI runtime. Run pixi run llvm-check.")
    for name in ("deox-llc", "deox-wasm", *RUNTIME):
        shutil.copy(workers / name, stage / name)
    for name in ("BUILD.ts", "README.md"):
        shutil.copy(HERE / name, stage / name)
    with (stage / "THIRD_PARTY.txt").open("w") as out:
        notices(crates, out)


def smoke(archive, tmp):
    digest, name = archive.with_suffix(".gz.sha256").read_text().split()
    with archive.open("rb") as f:
        if name != archive.name or digest != hashlib.file_digest(f, "sha256").hexdigest():
            sys.exit("Anvix checksum mismatch")
    with tarfile.open(archive) as tar:
        tar.extractall(tmp, filter="data")
    dx = tmp / "deox/bin/deox"
    # No development PATH, Cargo, Pixi, Clang or Zig for either worker.
    def run(*args, path="/missing"):
        sp.run([dx, *args], check=True, cwd=tmp, env={"PATH": path})

    run("check", ROOT / "examples/gui.dx")
    run("build", ROOT / "examples/pick.dx", "--emit", "obj", "-o", "pick.o")
    run("build", ROOT / "examples/ffi/math.dx", "--emit", "staticlib", "--function-cache",
        "--cache-dir", "cache", "-o", "libmath.a")
    run("build", ROOT / "examples/wasm/web.dx", "--emit", "wasm", "-o", "web.wasm")
    run("build", ROOT / "examples/wasm/wasi.dx", "--target", "wasm32-wasi", "-O2", "-o", "wasi.wasm")
    sp.run([sys.executable, ROOT / "tests/wasm/wasi.py", tmp / "wasi.wasm"], check=True)
    run("build", ROOT / "examples/pick.dx", "--emit", "obj", "--function-cache",
        "--cache-dir", "cache", "-o", "cached.o", path="/usr/bin:/bin")
    run("build", ROOT / "examples/pick.dx", "-o", "pick", path="/usr/bin:/bin")
    if sp.run([tmp / "pick"], env={}).returncode != 42:
        sys.exit("Native smoke test failed")
    # Build a separate SDK, then use only the relocated binaries to generate
    # its bindings, check them against the archive, and execute a client.
    example = ROOT / "examples/bridge"
    sdk = TARGET / "bridge-sdk"
    sp.run(["cargo", "build", "--locked", "--release", "--lib",
            "--manifest-path", example / "Cargo.toml", "--target-dir", sdk], check=True)
    gen = dx.with_name("deox-bindgen")
    for ext, flags in (("so", []), ("a", ["--check"])):
        sp.run([gen, sdk / f"release/libdesk.{ext}", "-o", "desk", *flags],
               cwd=tmp, env={"PATH": "/missing"}, check=True)
    app = tmp / "app"
    (app / "src").mkdir(parents=True)
    (app / "deox.toml").write_text('[dependencies]\ndesk={path="../desk"}\n')
    shutil.copy(example / "client.dx", app / "src/main.dx")
    run("build", app / "src/main.dx", "--link", sdk / "release/libdesk.so",
        "-o", "client", path="/usr/bin:/bin")
    if sp.run([tmp / "client"], env={}).returncode != 42:
        sys.exit("Relocated Rust SDK smoke test failed")
    # Only the binding generation step uses the Clang frontend. Checking
    # and compiling the generated declarations need just the distribution.
    sp.run([gen, "--header", "time.h", "--record", "timespec",
            "--function", "clock_gettime", "--constant", "CLOCK_MONOTONIC", "-o", "clock"],
           cwd=tmp, check=True)
    (app / "deox.toml").write_text('[dependencies]\nclock={path="../clock"}\n')
    shutil.copy(ROOT / "examples/cffi/clock.dx", app / "src/main.dx")
    run("check", app / "src/main.dx", "--all", "--borrow", "--strict")
    run("build", app / "src/main.dx", "--emit", "obj", "-o", "clock.o")
    run("build", app / "src/main.dx", "-o", "clock-client", path="/usr/bin:/bin")
    sp.run([tmp / "clock-client"], env={}, check=True)
    # Check the same source against a direct header, then install the
    # generated package from a monorepo using only the extracted CLI.
    manifest = app / "deox.toml"
    manifest.write_text('[dependencies]\nclock={header="time.h"}\n')
    run("build", app / "src/main.dx", "--cache-dir", "cache", "-o", "direct", path="/usr/bin:/bin")
    sp.run([tmp / "direct"], env={}, check=True)
    repo = tmp / "upstream"
    repo.mkdir()
    shutil.copytree(tmp / "clock", repo / "sdk/clock")
    (repo / "unused").write_text("outside the selected subtree")
    env = {"PATH": "/usr/bin:/bin", "DEOX_HOME": str(tmp / "home"),
           "GIT_CONFIG_NOSYSTEM": "1", "GIT_CONFIG_GLOBAL": "/dev/null"}
    for args in (["init", "--quiet", "--template=", "-b", "main"], ["add", "."],
                 ["-c", "user.name=Deox", "-c", "user.email=test@example.org", "commit", "-qm", "sdk"]):
        sp.run(["git", *args], cwd=repo, check=True, env=env)
    manifest.write_text("")
    sp.run([dx, "add", "clock", "--git", repo.as_uri(), "--subdir", "sdk/clock"],
           cwd=app, check=True, env=env)
    if list((tmp / "home").glob("git/*/*/tree/unused")):
        sys.exit("Unexpected file outside the sparse checkout")
    repo.rename(tmp / "offline")
    sp.run([dx, "build", "src/main.dx", "--locked", "--offline", "--emit", "obj", "-o", "git.o"],
           cwd=app, check=True, env=dict(env, PATH="/missing"))
    print(f"Verified {archive} ({archive.stat().st_size / 2**20:.1f} MiB)")


def main():
    if not shutil.which("anvix"):
        sys.exit("Install Anvix to package Deox. Building and testing use Cargo only.")
    OUT.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=TARGET) as work:
        stage = Path(work)
        prepare(stage)
        sp.run(["anvix", "package", ":deox", "--out-dir", stage / "out"], cwd=stage, check=True)
        archive = stage / "out" / f"deox-{HOST}.tar.gz"
        with tempfile.TemporaryDirectory(prefix="deox package ") as temp:
            smoke(archive, Path(temp))
        for file in (archive, archive.with_suffix(".gz.sha256")):
            file.replace(OUT / file.name)
        print(OUT / archive.name)


if __name__ == "__main__":
    main()
