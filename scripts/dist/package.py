"""Build a local Deox distribution, archive with Anvix and test after moving it."""
import hashlib
import json
import mmap
import os
import shutil
import subprocess as sp
import sys
import tarfile
import tempfile
import tomllib
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
TARGET = ROOT / "target"
OUT = TARGET / "dist"
HOST = "x86_64-unknown-linux-gnu"
VERSION = tomllib.loads((ROOT / "Cargo.toml").read_text())["workspace"]["package"]["version"]
ARCHIVE = f"deox-{VERSION}-{HOST}.tar.gz"
RUNTIME = ("wasm-runtime.o", "crt1-command.o", "libc.a", "libzigc.a", "libcompiler_rt.a")


def notices(crates, out, *, wasm=False, llvm=True):
    seen = set()

    def add(label, path):
        data = path.read_text(errors="replace")
        if data not in seen:
            out.write(f"\n--- {label} / {path.name} ---\n{data}\n")
            seen.add(data)

    packages = ("llvmdev", "lld") if wasm else ("llvmdev",)
    for name in packages if llvm else ():
        conda = Path(os.environ["CONDA_PREFIX"]) / "conda-meta"
        record, = conda.glob(f"{name}-[0-9]*.json")
        meta = json.loads(record.read_text())
        folder = Path(meta["link"]["source"]) / "info/licenses"
        files = sorted(f for f in folder.rglob("*") if f.is_file())
        if not files:
            sys.exit(f"Missing Pixi licenses for {name} at {folder}. Restore its package cache.")
        out.write(f"{name} {meta['version']} {meta['license']}\n")
        for file in files:
            add(name, file)
    if wasm:
        zig = shutil.which("zig")
        if not zig:
            sys.exit("Zig missing from PATH. Run mise install zig and activate mise.")
        # Official Zig archives put zig at the root, Homebrew uses bin/zig.
        folder = Path(zig).resolve().parent
        license_file = (folder.parent if folder.name == "bin" else folder) / "LICENSE"
        if not license_file.is_file():
            sys.exit(f"Missing Zig license at {license_file}. Run mise exec -- pixi run package-wasm.")
        version = sp.check_output([zig, "version"], text=True).strip()
        add(f"Zig {version}", license_file)
        return
    # lib/collections.dx is part of the embedded standard library. Its
    # third-party notices are not discoverable through the Cargo build.
    add("hashbrown 0.17.2 (adapted in std::collections)", ROOT / "lib/LICENSE-hashbrown")
    # The usage crates ship NOTICE.md and refer to the workspace's MIT file.
    # From jdx/usage at 2e743664aec23f6a2032d266a1d4fcc861e9b818.
    add("usage", HERE / "usage-LICENSE")
    for manifest in sorted(crates, key=lambda p: p.parent.name):
        pkg = tomllib.loads(manifest.read_text())["package"]
        out.write(f"{pkg['name']} {pkg['version']} {pkg.get('license', '')}\n")
        for file in sorted(manifest.parent.iterdir()):
            if file.is_file() and file.name.upper().startswith(("LICENSE", "NOTICE", "COPYING")):
                add(pkg["name"], file)


def build_env():
    # file!() and panic locations otherwise include the packager's home
    # directory, registry and temporary checkout. Preserve caller flags.
    env = dict(os.environ, DEOX_DIST="1")
    flags = env.get("CARGO_ENCODED_RUSTFLAGS", "\x1f".join(env.get("RUSTFLAGS", "").split()))
    paths = [
        (Path.home(), "/build"),
        (Path(env.get("CARGO_HOME", Path.home() / ".cargo")), "/cargo"),
        (Path(sp.check_output(["rustc", "--print", "sysroot"], text=True).strip()), "/rustc"),
        (ROOT, "/deox"),
        (TARGET.resolve(), "/target"),
    ]
    options = [f"--remap-path-prefix={p}={alias}" for p, alias in paths if p.is_absolute() and p.parent != p]
    env["CARGO_ENCODED_RUSTFLAGS"] = "\x1f".join(filter(None, [flags, *options]))
    return env


def copy_runtime(src, dest):
    if src.suffix == ".o":
        sp.run(["llvm-strip", "--strip-debug", src, "-o", dest], check=True)
        return
    # Zig archives record absolute cache paths as member names. Read members
    # in order with the pinned llvm-ar, never extracting those paths. Number
    # members since WASI libc contains multiple objects named errno.o.
    with tempfile.TemporaryDirectory(dir=dest.parent) as tmp:
        stripped = Path(tmp) / "stripped.a"
        sp.run(["llvm-strip", "--strip-debug", src, "-o", stripped], check=True)
        listing = sp.check_output(["llvm-ar", "tv", stripped]).splitlines()
        data = sp.check_output(["llvm-ar", "p", stripped])
        members = []
        start = 0
        for i, line in enumerate(listing):
            end = start + int(line.split()[2])
            if end > len(data) or data[start:start + 8] != b"\0asm\1\0\0\0":
                sys.exit(f"Invalid WebAssembly archive member {i} in {src.name}")
            member = f"unit{i}.o"
            (Path(tmp) / member).write_bytes(data[start:end])
            members.append(member)
            start = end
        if not members or start != len(data):
            sys.exit(f"Invalid WebAssembly archive {src.name}")
        sp.run(["llvm-ar", "rcsD", dest, *members], cwd=tmp, check=True)
        if sp.check_output(["llvm-ar", "p", dest]) != data:
            sys.exit(f"WebAssembly objects changed while repacking {src.name}")


def prepare(stage, target=None):
    cmd = ["cargo", "zigbuild", "--target", target] if target else ["cargo", "build"]
    build = sp.check_output(
        [*cmd, "--locked", "--release", "-p", "deox", "-p", "deox-bindgen",
         "--target-dir", TARGET / "dist-build", "--message-format=json-render-diagnostics"],
        cwd=ROOT, env=build_env(), text=True)
    crates = set()
    workers = None
    for msg in map(json.loads, build.splitlines()):
        if msg["reason"] == "compiler-artifact":
            if msg["executable"]:
                binary = Path(msg["executable"])
                dest = stage / binary.name
                if target and target.endswith("-apple-darwin"):
                    # Preserve the ad hoc signature produced by the Mach-O linker.
                    shutil.copy(binary, dest)
                else:
                    sp.run(["llvm-strip", "--strip-unneeded", binary, "-o", dest], check=True)
            if msg["package_id"].startswith("registry+"):
                crates.add(Path(msg["manifest_path"]))
        if msg["reason"] == "build-script-executed":
            env = dict(msg["env"])
            if env.get("DEOX_DEBUG_WORKER") == "deox-llc":
                workers = Path(msg["out_dir"])
    if target:
        if workers is not None:
            sys.exit("Cross package must not contain the Linux x86-64 worker")
        shutil.copy(HERE / "CROSS.md", stage / "README.md")
    else:
        if workers is None:
            sys.exit("Missing native worker. Run pixi run llvm-check.")
        shutil.copy(workers / "deox-llc", stage / "deox-llc")
        shutil.copy(HERE / "README.md", stage / "README.md")
    for name in ("LICENSE", "CHANGELOG.md"):
        shutil.copy(ROOT / name, stage / name)
    shutil.copy(ROOT / "examples/hello.dx", stage / "hello.dx")
    (stage / "VERSION").write_text(f"{VERSION}\n")
    with (stage / "THIRD_PARTY.txt").open("w") as out:
        notices(crates, out, llvm=target is None)


def check_digest(archive):
    digest, name = archive.with_suffix(".gz.sha256").read_text().split()
    with archive.open("rb") as f:
        if name != archive.name or digest != hashlib.file_digest(f, "sha256").hexdigest():
            sys.exit(f"Checksum mismatch for {archive}")
    return digest


def smoke(archive, tmp):
    check_digest(archive)
    with tarfile.open(archive) as tar:
        tar.extractall(tmp, filter="data")
    prefix = tmp / "deox"
    dx = prefix / "bin/deox"
    gen = dx.with_name("deox-bindgen")
    for directory in (prefix / "bin", prefix / "libexec/deox"):
        for file in directory.iterdir():
            with file.open("rb") as f, mmap.mmap(f.fileno(), 0, access=mmap.ACCESS_READ) as data:
                for base in (Path.home(), ROOT, TARGET.resolve(), Path(os.environ["CONDA_PREFIX"])):
                    if base.parent != base and data.find(os.fsencode(base) + b"/") >= 0:
                        sys.exit(f"Local build path in {file.name}")
    if (prefix / "VERSION").read_text().strip() != VERSION:
        sys.exit("Wrong version in archive")
    for name in ("LICENSE", "CHANGELOG.md"):
        if (prefix / name).read_bytes() != (ROOT / name).read_bytes():
            sys.exit(f"Incorrect {name} in archive")
    if (ROOT / "lib/LICENSE-hashbrown").read_text() not in (prefix / "THIRD_PARTY.txt").read_text():
        sys.exit("Missing hashbrown notice")
    for binary in (dx, gen):
        for flag in ("--version", "-V"):
            text = sp.check_output([binary, flag], cwd=tmp, env={"PATH": "/missing"}, text=True)
            if text.strip() != f"{binary.name} {VERSION}":
                sys.exit(f"Unexpected {binary.name} {flag} output: {text!r}")

    if {p.name for p in (prefix / "libexec/deox").iterdir()} != {"deox-llc"}:
        sys.exit("The native package must only bundle the native worker")
    def run(*args, path="/missing"):
        sp.run([dx, *args], check=True, cwd=tmp, env={"PATH": path})

    hello = prefix / "examples/hello.dx"
    run("check", hello, "--strict", "--borrow")
    run("test", hello, "--cache-dir", "cache", path="/usr/bin:/bin")
    run("build", hello, "--cache-dir", "cache", "--function-cache",
        "-o", "hello", path="/usr/bin:/bin")
    if sp.check_output([tmp / "hello"], cwd=tmp, env={}) != b"Hello, Deox! 42\n":
        sys.exit("Bundled hello example produced unexpected output")
    run("build", hello, "-O2", "--codegen-units=3", "-o", "optimized", path=os.environ["PATH"])
    if sp.check_output([tmp / "optimized"], cwd=tmp, env={}) != b"Hello, Deox! 42\n":
        sys.exit("Optimized hello example produced unexpected output")
    # Track application size independently of the compiler and its LLVM worker.
    for name, limit in (("hello", 32 * 1024), ("json_stream", 64 * 1024)):
        exe = tmp / f"{name}.size"
        src = hello if name == "hello" else ROOT / "examples/json_stream.dx"
        run("build", src, "-O2", "-o", exe, path="/usr/bin:/bin")
        run("size", exe)
        sp.run(["/usr/bin/strip", exe], check=True)
        size = exe.stat().st_size
        print(f"{name} stripped: {size} bytes (budget {limit})", flush=True)
        if size > limit:
            sys.exit(f"Application size budget exceeded for {name}")
    run("check", ROOT / "examples/gui.dx")
    run("build", ROOT / "examples/pick.dx", "--emit", "obj", "-o", "pick.o")
    run("build", ROOT / "examples/ffi/math.dx", "--emit", "staticlib", "--function-cache",
        "--cache-dir", "cache", "-o", "libmath.a")
    web = ROOT / "examples/wasm/web.dx"
    run("check", web, "--target", "wasm32-freestanding")
    missing = sp.run([dx, "build", web, "--emit", "wasm", "-o", "missing.wasm"],
                     check=False, cwd=tmp, env={"PATH": "/missing"}, capture_output=True, text=True)
    if not missing.returncode or "optional Deox Wasm component" not in missing.stderr:
        sys.exit(f"Expected missing Wasm toolchain diagnostic: {missing.stderr}")
    smoke_wasm(dx, tmp, path=os.environ["PATH"])
    run("build", ROOT / "examples/pick.dx", "--emit", "obj", "--function-cache",
        "--cache-dir", "cache", "-o", "cached.o", path=os.environ["PATH"])
    run("build", ROOT / "examples/pick.dx", "-o", "pick", path="/usr/bin:/bin")
    if sp.run([tmp / "pick"], env={}, check=False).returncode != 42:
        sys.exit("Native smoke test failed")
    # Build a separate SDK, then use only the relocated binaries to generate
    # its bindings, check them against the archive, and execute a client.
    example = ROOT / "examples/bridge"
    sdk = TARGET / "bridge-sdk"
    sp.run(["cargo", "build", "--locked", "--release", "--lib",
            "--manifest-path", example / "Cargo.toml", "--target-dir", sdk], check=True)
    for ext, flags in (("so", []), ("a", ["--check"])):
        sp.run([gen, sdk / f"release/libdesk.{ext}", "-o", "desk", *flags],
               cwd=tmp, env={"PATH": "/missing"}, check=True)
    app = tmp / "app"
    (app / "src").mkdir(parents=True)
    (app / "deox.toml").write_text('[dependencies]\ndesk={path="../desk"}\n')
    shutil.copy(example / "client.dx", app / "src/main.dx")
    run("build", app / "src/main.dx", "--link", sdk / "release/libdesk.so",
        "-o", "client", path="/usr/bin:/bin")
    if sp.run([tmp / "client"], env={}, check=False).returncode != 42:
        sys.exit("Relocated Rust SDK smoke test failed")
    # Only the binding generation step uses the Clang frontend. Checking
    # and compiling the generated declarations need just the distribution.
    sp.run([gen, "--header", "time.h", "--record", "timespec",
            "--function", "clock_gettime", "--constant", "CLOCK_MONOTONIC", "-o", "clock"],
           cwd=tmp, check=True)
    (app / "deox.toml").write_text('[dependencies]\nclock={path="../clock"}\n')
    shutil.copy(ROOT / "examples/cffi/clock.dx", app / "src/main.dx")
    run("check", app / "src/main.dx", "--all", "--borrow", "--strict")
    # An automatic project cache must not add an ld.lld dependency to the
    # bundled worker's single-object output. Exercise both the cold and hit paths.
    cache_env = {"PATH": "/missing", "XDG_CACHE_HOME": str(tmp / "xdg")}
    obj = [dx, "build", app / "src/main.dx", "--emit", "obj", "-o", "clock.o", "--timings"]
    for hit in (False, True):
        (tmp / "clock.o").unlink(missing_ok=True)
        result = sp.run(obj, cwd=tmp, env=cache_env, check=True, text=True, stderr=sp.PIPE)
        if ("source + object cache hit" in result.stderr) != hit or not (tmp / "clock.o").is_file():
            sys.exit(f"Unexpected object cache result: {result.stderr}")
    sp.run([dx, "clean"], cwd=app, env=cache_env, check=True)
    if any((tmp / "xdg/deox/build").rglob("*.dxs")):
        sys.exit("Project cache was not cleaned")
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


def smoke_wasm(dx, tmp, *, path):
    for src, target, name in (
        ("examples/wasm/web.dx", "wasm32-freestanding", "web.wasm"),
        ("examples/wasm/wasi.dx", "wasm32-wasi", "wasi.wasm"),
        ("tests/wasm/output.dx", "wasm32-wasi", "output.wasm"),
    ):
        sp.run([dx, "build", ROOT / src, "--target", target, "-O2", "--no-cache", "-o", name],
               cwd=tmp, env={"PATH": path, "ZIG_GLOBAL_CACHE_DIR": str(tmp / "zig-cache")}, check=True)
    sp.run([sys.executable, ROOT / "tests/wasm/wasi.py", tmp / "wasi.wasm", tmp / "output.wasm"], check=True)


def package_wasm():
    # Reuse the development build's LLVM worker. Never put optional components
    # in target/dist, which is reserved for public release assets.
    build = sp.check_output(
        ["cargo", "build", "--locked", "-p", "deox", "--message-format=json-render-diagnostics"],
        cwd=ROOT, text=True)
    for msg in map(json.loads, build.splitlines()):
        if msg["reason"] == "build-script-executed":
            env = dict(msg["env"])
            worker = Path(env.get("DEOX_WASM_WORKER", ""))
            if worker.is_absolute() and worker.is_file() and env.get("DEOX_WASI_RUNTIME"):
                break
    else:
        sys.exit("Missing development Wasm worker. Run pixi run llvm-check.")
    dest = TARGET / "components/wasm" / VERSION
    dest.mkdir(parents=True, exist_ok=True)
    shutil.copy(ROOT / "LICENSE", dest / "LICENSE")
    shutil.copy(worker, dest / "deox-wasm")
    for name in RUNTIME:
        copy_runtime(worker.with_name(name), dest / name)
    with (dest / "THIRD_PARTY.txt").open("w") as out:
        notices([], out, wasm=True)
    print(dest)


def pack(stage, target, binaries):
    files = {name: name for name in ("README.md", "LICENSE", "CHANGELOG.md", "VERSION", "THIRD_PARTY.txt")}
    files["examples/hello.dx"] = "hello.dx"
    files.update({f"bin/{name}": name for name in binaries})
    if target == HOST:
        files["libexec/deox/deox-llc"] = "deox-llc"
    else:
        files["REVISION"] = "REVISION"
    rule = {"name": "deox", "format": "tar.gz", "prefix": "deox", "files": files}
    (stage / "BUILD.ts").write_text('import { archive } from "anvix/package";\narchive(' + json.dumps(rule) + ");\n")
    sp.run(["anvix", "package", ":deox", "--target", target, "--out-dir", stage / "out"], cwd=stage, check=True)
    raw = stage / "out" / f"deox-{target}.tar.gz"
    digest = check_digest(raw)
    archive = raw.rename(raw.with_name(f"deox-{VERSION}-{target}.tar.gz"))
    archive.with_suffix(".gz.sha256").write_text(f"{digest}  {archive.name}\n")
    if target == HOST:
        with tempfile.TemporaryDirectory(prefix="deox package ") as temp:
            smoke(archive, Path(temp))
    else:
        check_digest(archive)
    for file in (archive, archive.with_suffix(".gz.sha256")):
        file.replace(OUT / file.name)
    print(OUT / archive.name)


def main():
    if sys.argv[1:] == ["--wasm"]:
        return package_wasm()
    if sys.argv[1:]:
        sys.exit("usage: package.py [--wasm]")
    if not shutil.which("anvix"):
        sys.exit("Install Anvix to package Deox. Building and testing use Cargo only.")
    OUT.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=TARGET) as work:
        stage = Path(work)
        prepare(stage)
        pack(stage, HOST, ("deox", "deox-bindgen"))


if __name__ == "__main__":
    main()
