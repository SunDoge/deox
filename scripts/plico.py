"""Native Plico previews accept a JSON fixture at launch, without a watcher."""
import argparse
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

import plico_native as native_build
from plico_native import ROOT, OUT, HOST, CARGO

PACKAGE = ROOT / "packages/plico"
EXAMPLE = ROOT / "examples/plico/src/main.dx"


def prepare(host_only=False):
    checkout = Path(os.getenv("PLICO_DIR", ROOT.parent.parent / "projects/plico")).resolve()
    for name in ("plico-tree", "plico-desktop", "plico-wasm"):
        if not (checkout / "crates" / name / "Cargo.toml").is_file():
            sys.exit(f"Missing {name} in {checkout}. Set PLICO_DIR to your Plico checkout.")
    OUT.mkdir(exist_ok=True, parents=True)
    link = OUT / "checkout"
    if not link.is_symlink() or link.resolve() != checkout:
        if link.exists() and not link.is_symlink():
            sys.exit(f"Cannot replace directory {link} with a Plico symlink")
        with tempfile.TemporaryDirectory(dir=OUT) as tmp:
            staging = Path(tmp) / "checkout"
            staging.symlink_to(checkout, target_is_directory=True)
            staging.replace(link)
    if host_only:
        return
    if "DEOX" not in os.environ:
        os.environ["DEOX"] = str(native_build.compiler())
    else:
        exe = shutil.which(os.environ["DEOX"])
        if not exe:
            sys.exit(f"DEOX not executable: {os.environ['DEOX']}")
        os.environ["DEOX"] = str(Path(exe).resolve())


def package_dirs(app):
    """Find this Deox package and all local path dependencies."""
    import tomllib

    seen = set()

    def add(root):
        if root in seen:
            return
        seen.add(root)
        manifest = root / "deox.toml"
        if manifest.is_file():
            with manifest.open("rb") as f:
                for dep in tomllib.load(f).get("dependencies", {}).values():
                    add((root / dep["path"]).resolve())

    add(next((p for p in app.parents if (p / "deox.toml").is_file()), app.parent))
    return os.pathsep.join(str(root) for root in sorted(seen))


def host(app, native=False, preview=False, test=False):
    if native and not test:
        return native_build.build(app, preview)
    args = [CARGO, "test" if test else "build", "--locked",
            "--manifest-path", HOST / "Cargo.toml", "--target-dir", OUT / "cargo"]
    if native:
        args += ["--release", "--no-default-features"]
        if preview:
            args += ["--features", "preview"]
    subprocess.run(args, cwd=ROOT, check=True)
    return OUT / "cargo" / ("release" if native else "debug") / "deox-plico"


def dev_env(app, directory):
    buffers = directory / "buffers.o"
    subprocess.run(["clang", "--target=wasm32-unknown-unknown", "-ffreestanding", "-O2",
                    "-Wall", "-Werror", "-c", PACKAGE / "buffers.c", "-o", buffers], check=True)
    return dict(os.environ, DEOX_APP=str(app), DEOX_PLICO_WATCH=package_dirs(app),
                DEOX_PLICO_BUFFERS=str(buffers), PLICO_WASM_MODULE=str(directory / "ui.wasm"))


def main():
    if len(sys.argv) < 2 or sys.argv[1] not in ("dev", "build", "capture"):
        sys.exit("Expected dev, build or capture")
    mode = sys.argv[1]
    parser = argparse.ArgumentParser(prog=f"plico{'-' + mode if mode != 'dev' else ''}")
    parser.add_argument("app", nargs="?", type=Path, default=os.getenv("DEOX_APP", EXAMPLE))
    if mode == "build":
        parser.add_argument("--host-only", action="store_true",
                            help="prepare the Rust host independently of any Deox application")
        parser.add_argument("--out-dir", type=Path, default=OUT,
                            help="publish the program and its preview library here")
        parser.add_argument("--preview", action="store_true",
                            help="build a reusable native preview with state injection")
    else:
        parser.add_argument("--state", metavar="JSON|FILE|-", help="initial state fields, JSON file or stdin")
    if mode == "dev":
        parser.add_argument("--watch", action="store_true", help="use the existing live Wasm host")
    if mode == "capture":
        parser.add_argument("--scenario", type=Path, help="Plico preview scenario with optional state and steps")
        parser.add_argument("-o", "--output", type=Path, help="destination PNG")
    args = parser.parse_args(sys.argv[2:])
    if mode == "dev" and args.watch and args.state is not None:
        parser.error("--state starts a native preview and cannot be combined with --watch")
    if mode == "build" and args.host_only:
        if args.out_dir != OUT:
            parser.error("--out-dir is for publishing an application")
        prepare(host_only=True)
        print(native_build.runtime(args.preview, force=True)[0])
        return
    app = args.app.resolve()
    if not app.is_file():
        sys.exit(f"Missing Deox entry: {app}")
    prepare()
    if mode == "build":
        compiled = host(app, native=True, preview=args.preview)
        output = args.out_dir.absolute()
        output.mkdir(parents=True, exist_ok=True)
        published = output / ("deox-plico-preview" if args.preview else "deox-plico")
        if args.preview:
            name = native_build.PREVIEW_LIB
            native_build.publish(compiled.parent / name, output / name)
        native_build.publish(compiled, published)
        print(published)
        return
    if mode == "dev" and args.watch:
        binary = host(app)
        with tempfile.TemporaryDirectory(dir=OUT) as tmp:
            subprocess.run([binary], env=dev_env(app, Path(tmp)), check=True)
        return

    env = os.environ.copy()
    if args.state is not None:
        data = args.state
        if data != "-" and not data.lstrip().startswith(("{", "[")):
            path = Path(data)
            if not path.is_file():
                parser.error(f"missing state file: {path}")
            data = "@" + str(path.resolve())
        env["DEOX_PLICO_STATE"] = data
    if mode == "capture":
        if args.scenario:
            env["DEOX_PLICO_SCENARIO"] = str(args.scenario.resolve())
        if args.output:
            env["DEOX_PLICO_CAPTURE"] = str(args.output.absolute())
        env.setdefault("DEOX_PLICO_CAPTURE", str(OUT / "preview.png"))
    binary = host(app, native=True, preview=True)
    subprocess.run([binary], env=env, check=True)
    if mode == "capture":
        print(env["DEOX_PLICO_CAPTURE"])


if __name__ == "__main__":
    try:
        main()
    except KeyboardInterrupt:
        sys.exit(130)
    except subprocess.CalledProcessError as exc:
        sys.exit(exc.returncode)
