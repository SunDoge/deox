"""Link a Deox application to a reusable native Plico host on Linux."""
from contextlib import contextmanager
import fcntl
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import subprocess as sp
import sys
import tempfile
import time

ROOT = Path(__file__).resolve().parents[1]
OUT = ROOT / "target/plico"
HOST = ROOT / "crates/deox-plico"
CARGO = os.environ.get("CARGO", "cargo")
RUSTC = os.environ.get("RUSTC", "rustc")
NATIVE = OUT / "native"
PREVIEW_LIB = "libdeox_plico_preview.so"
RELEASE_LIB = "libdeox_plico_release.a"


def timing(label, start):
    if os.getenv("DEOX_PLICO_TIMINGS"):
        print(f"Plico {label}: {(time.perf_counter_ns()-start)/1e6:.3f} ms", file=sys.stderr)


@contextmanager
def locked(directory):
    directory.mkdir(parents=True, exist_ok=True)
    with (directory / ".lock").open("a") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX)
        yield


def publish(src, dst):
    """Publish a complete artifact without truncating a running executable."""
    if dst.is_file() and src.samefile(dst):
        return
    with tempfile.TemporaryDirectory(dir=dst.parent) as tmp:
        new = Path(tmp) / dst.name
        try:
            os.link(src, new)
        except OSError:
            shutil.copy2(src, new)
        new.replace(dst)


def digest(*parts):
    h = hashlib.blake2b(digest_size=24)
    for part in parts:
        data = part if isinstance(part, bytes) else os.fsencode(part)
        h.update(len(data).to_bytes(8, "little"))
        h.update(data)
    return h.hexdigest()


def identity(paths, *, source=False):
    """Stamp the exact inputs in the build tool's dependency report."""
    h = hashlib.blake2b(digest_size=24)
    for path in paths:
        m = os.stat(path)
        # Publishing an artifact via hardlink changes its ctime.
        stamp = m.st_ctime_ns if source else m.st_mtime_ns
        h.update(os.fsencode(path))
        h.update(f":{m.st_dev}:{m.st_ino}:{m.st_size}:{stamp}\n".encode())
    return h.hexdigest()


def dependencies(depfile):
    line = depfile.read_text().replace("\\\n", " ").splitlines()[0]
    # Cargo escapes spaces in filenames. Quotes are ordinary Make characters.
    raw = line.split(": ", 1)[1]
    paths = [p.replace("\0", " ") for p in raw.replace("\\ ", "\0").split()]
    return [str(ROOT / path) for path in paths]


def fresh(stamp, artifact, key):
    try:
        data = json.loads(stamp.read_text())
        if (data["key"] == key and data["artifact"] == identity([artifact])
                and data["inputs"] == identity(data["paths"], source=True)):
            return data
    except (KeyError, ValueError, TypeError, OSError):
        pass
    return None


def remember(stamp, artifact, key, paths, **extra):
    try:
        paths = sorted(set(map(str, paths)))
        data = dict(key=key, artifact=identity([artifact]), paths=paths,
                    inputs=identity(paths, source=True), **extra)
        with tempfile.NamedTemporaryFile("w", dir=stamp.parent, delete=False) as f:
            json.dump(data, f)
        Path(f.name).replace(stamp)
    except OSError:
        # A cache miss is preferable to reusing an incompletely tracked build.
        stamp.unlink(missing_ok=True)


def rust_key(mode):
    names = ("RUSTFLAGS", "CARGO_ENCODED_RUSTFLAGS", "CARGO_BUILD_TARGET",
             "RUSTUP_TOOLCHAIN", "RUSTUP_HOME", "CARGO_HOME", "CONDA_PREFIX",
             "CC", "CFLAGS", "LIBRARY_PATH", "LD_LIBRARY_PATH", "PKG_CONFIG_PATH")
    home = Path(os.getenv("CARGO_HOME", Path.home() / ".cargo"))
    config = [ROOT / "rust-toolchain", ROOT / "rust-toolchain.toml",
              Path(os.getenv("RUSTUP_HOME", Path.home() / ".rustup")) / "settings.toml"]
    for directory in (home, ROOT / ".cargo"):
        config.extend([directory / "config.toml", directory / "config"])
    if mode == "deox":
        config.append(ROOT / "Cargo.lock")
    overrides = sorted(f"{k}={v}" for k, v in os.environ.items()
                       if k.startswith(("CARGO_PROFILE_RELEASE_", "CARGO_TARGET_")))
    tools = [shutil.which(name) for name in (CARGO, RUSTC)]
    return digest(mode, CARGO, RUSTC, Path(__file__).read_bytes(),
                  *(os.getenv(k, "") for k in names), *overrides,
                  identity([p for p in config + tools if p and os.path.isfile(p)], source=True))


def compiler():
    binary = ROOT / "target/release/deox"
    stamp = NATIVE / "compiler.json"
    with locked(NATIVE):
        key = rust_key("deox")
        if not fresh(stamp, binary, key):
            sp.run([CARGO, "build", "--release", "--locked", "--bin", "deox",
                    "--target-dir", ROOT / "target"], cwd=ROOT, check=True)
            paths = dependencies(binary.with_suffix(".d"))
            paths.extend(ROOT / p for p in ("Cargo.toml", "crates/deox/Cargo.toml",
                         "crates/deox/build.rs", "crates/deox-compiler/Cargo.toml",
                         "lib/Cargo.toml", "lib/build.rs", "lib", "pixi.lock"))
            remember(stamp, binary, key, paths)
    return binary


def runtime(preview, force=False):
    """Cargo sees only the Rust platform, never an application or its schema."""
    start = time.perf_counter_ns()
    mode = "preview" if preview else "release"
    lib = NATIVE / (PREVIEW_LIB if preview else RELEASE_LIB)
    stamp = NATIVE / f"{mode}.json"
    cargo_out = OUT / "cargo"
    checkout = (OUT / "checkout").resolve()
    with locked(NATIVE):
        key = digest(rust_key(mode), checkout)
        saved = None if force else fresh(stamp, lib, key)
        if (saved and isinstance(saved.get("libs"), list)
                and isinstance(saved.get("rust_bin"), str)):
            libs = saved["libs"]
            rust_bin = Path(saved["rust_bin"])
            timing("host reused", start)
        else:
            args = [CARGO, "rustc", "--lib", "--manifest-path", HOST / "Cargo.toml",
                    "--release", "--locked", "--no-default-features", "--target-dir", cargo_out]
            if preview:
                args += ["--features", "preview", "--crate-type", "cdylib"]
            else:
                args += ["--crate-type", "staticlib", "--", "--print", "native-static-libs"]
            result = sp.run(args, cwd=ROOT, stderr=sp.PIPE, text=True)
            print(result.stderr, end="", file=sys.stderr)
            result.check_returncode()
            libs = []
            if not preview:
                match = re.search(r"^note: native-static-libs: (.+)$", result.stderr, re.M)
                if not match:
                    sys.exit("rustc did not report native-static-libs")
                libs = match[1].split()
            product = cargo_out / "release" / ("libdeox_plico.so" if preview else "libdeox_plico.a")
            paths = dependencies(product.with_suffix(".d"))
            paths.extend([HOST / "Cargo.toml", HOST / "Cargo.lock", checkout / "Cargo.toml"])
            paths.extend(checkout.glob("crates/*/Cargo.toml"))
            # Match rustc's bundled LLD. Query its location only when preparing
            # the host, so a normal application edit never starts rustc.
            libdir = sp.check_output([RUSTC, "--print", "target-libdir"], cwd=ROOT, text=True)
            rust_bin = Path(libdir.strip()).parent / "bin"
            paths.extend(tool for tool in (rust_bin / "rust-lld", rust_bin / "gcc-ld/ld.lld")
                         if tool.is_file())
            publish(product, lib)
            remember(stamp, lib, key, paths, libs=libs, rust_bin=str(rust_bin))
            timing("host cargo", start)
        if not all(isinstance(name, str) and re.fullmatch(r"-l[\w.+-]+", name) for name in libs):
            sys.exit("unsupported rustc native library list")
    return lib, libs, rust_bin


def entry(directory, bindings, preview):
    """Compile only the typed adapter when generated Rust declarations change."""
    start = time.perf_counter_ns()
    src = HOST / "entry.rs"
    key = digest(rust_key("entry"), "preview" if preview else "release",
                 src.read_bytes(), (HOST / "src/abi.rs").read_bytes(), bindings.read_bytes())
    obj = directory / "entry.o"
    stamp = directory / "entry.json"
    if not fresh(stamp, obj, key):
        args = [RUSTC, "--edition=2024", "--crate-type=lib", "--emit=obj",
                "-Cpanic=abort", "-Copt-level=2", "-Crelocation-model=pic", src]
        if preview:
            args += ["--cfg", 'feature="preview"']
        tmp = bindings.parent / "entry.o"
        sp.run([*args, "-o", tmp], check=True, env=dict(os.environ, DEOX_BINDINGS=str(bindings)))
        tmp.replace(obj)
        remember(stamp, obj, key, [])
        timing("adapter rustc", start)
    else:
        timing("adapter reused", start)
    return obj


def link(directory, archive, obj, lib, libs, rust_bin, preview):
    start = time.perf_counter_ns()
    exe = directory / "deox-plico"
    stamp = directory / "link.json"
    # Link the Rust host against host libraries, not the Conda sysroot.
    cc = Path("/usr/bin/cc")
    tools = [obj, lib, cc]
    args = [str(cc), "-pie", "-Wl,--gc-sections"]
    driver = rust_bin / "gcc-ld"
    if (driver / "ld.lld").is_file() and (rust_bin / "rust-lld").is_file():
        args += [f"-B{driver}/", "-fuse-ld=lld"]
        tools.extend([driver / "ld.lld", rust_bin / "rust-lld"])
    else:
        tools.append("/usr/bin/ld")
    args.append("-B/usr/bin/")
    if preview:
        libs = ["-L" + str(lib.parent), "-ldeox_plico_preview", "-Wl,-rpath,$ORIGIN", "-lm"]
    else:
        libs = [str(lib), *libs]
    key = digest(archive.read_bytes(), identity(tools), *args, *libs)
    if not fresh(stamp, exe, key):
        depfile = archive.parent / "link.d"
        new = archive.parent / "app"
        sp.run([*args, obj, archive, *libs, "-Xlinker", "--dependency-file",
                "-Xlinker", depfile, "-o", new], check=True, cwd=ROOT)
        deps = [p for p in dependencies(depfile) if Path(p) not in (archive, obj, lib)]
        new.replace(exe)
        remember(stamp, exe, key, deps)
        timing("link", start)
    else:
        timing("link reused", start)
    if preview:
        publish(lib, directory / lib.name)
    return exe


def app_dir(app, preview):
    return NATIVE / digest(app.resolve(), "debug" if preview else "release")


def build(app, preview):
    lib, libs, rust_bin = runtime(preview)
    mode, opt = ("debug", "-O0") if preview else ("release", "-O2")
    directory = app_dir(app, preview)
    with locked(directory), tempfile.TemporaryDirectory(dir=directory) as tmp:
        tmp = Path(tmp)
        archive = tmp / "app.a"
        bindings = tmp / "bindings.rs"
        dx = [os.environ["DEOX"], "build", app, "--profile", mode, opt]
        args = [*dx, "--emit", "staticlib", "--rust-bindings", bindings,
                "--cache-dir", directory / "cache", "-o", archive]
        if preview:
            args.append("--function-cache")
        if os.getenv("DEOX_PLICO_TIMINGS"):
            args.append("--timings")
        start = time.perf_counter_ns()
        result = sp.run(args, stderr=sp.PIPE, text=True)
        if (preview and result.returncode
                and "--function-cache requires --cache-dir and the native Pixi debug backend" in result.stderr):
            # An externally supplied Deox may have no matching batch worker.
            print("Plico: native LLVM worker unavailable, using Clang", file=sys.stderr)
            args.remove("--function-cache")
            sp.run(args, check=True)
        else:
            print(result.stderr, end="", file=sys.stderr)
            result.check_returncode()
        timing("Deox", start)
        obj = entry(directory, bindings, preview)
        return link(directory, archive, obj, lib, libs, rust_bin, preview)
