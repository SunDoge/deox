"""Native Plico previews accept a JSON fixture at launch, without a watcher."""
import argparse
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import tomllib

ROOT = Path(__file__).resolve().parents[1]
OUT = ROOT / "target/plico"
HOST = ROOT / "rust/deox-plico"
PACKAGE = ROOT / "packages/plico"
EXAMPLE = ROOT / "examples/plico/src/main.dx"
CARGO = os.environ.get("CARGO", "cargo")


def prepare():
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
    if "DEOX" not in os.environ:
        subprocess.run([CARGO, "build", "--release", "--locked", "--bin", "deox",
                        "--target-dir", ROOT / "target"], cwd=ROOT, check=True)
        os.environ["DEOX"] = str(ROOT / "target/release/deox")
    else:
        exe = shutil.which(os.environ["DEOX"])
        if not exe:
            sys.exit(f"DEOX not executable: {os.environ['DEOX']}")
        os.environ["DEOX"] = str(Path(exe).resolve())


def package_dirs(app):
    """Find this Deox package and all local path dependencies."""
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
    env = dict(os.environ, DEOX_APP=str(app), DEOX_PLICO_WATCH=package_dirs(app))
    args = [CARGO, "test" if test else "build", "--locked",
            "--manifest-path", HOST / "Cargo.toml", "--target-dir", OUT / "cargo"]
    if native:
        args += ["--release", "--no-default-features"]
        if preview:
            args += ["--features", "preview"]
    subprocess.run(args, env=env, cwd=ROOT, check=True)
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
    app = args.app.resolve()
    if not app.is_file():
        sys.exit(f"Missing Deox entry: {app}")
    prepare()
    if mode == "build":
        # Cargo uses one filename for different feature sets. A later capture
        # test must never replace a native binary someone plans to distribute.
        compiled = host(app, native=True, preview=args.preview)
        published = OUT / ("deox-plico-preview" if args.preview else "deox-plico")
        with tempfile.TemporaryDirectory(dir=OUT) as tmp:
            copy = Path(tmp) / "deox-plico"
            shutil.copy2(compiled, copy)
            copy.replace(published)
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
