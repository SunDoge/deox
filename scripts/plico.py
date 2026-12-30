"""Build the optional Plico host once. Editing a .dx file never invokes Cargo."""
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
    """Watch this Deox package and all local path dependencies."""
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
    mode = sys.argv[1]
    app = Path(sys.argv[2] if len(sys.argv) > 2 else os.getenv("DEOX_APP", EXAMPLE)).resolve()
    if not app.is_file():
        sys.exit(f"Missing Deox entry: {app}")
    prepare()
    if mode == "build":
        # Cargo uses one filename for different feature sets. A later capture
        # test must never replace a native binary someone plans to distribute.
        compiled = host(app, native=True)
        published = OUT / "deox-plico"
        with tempfile.TemporaryDirectory(dir=OUT) as tmp:
            copy = Path(tmp) / "deox-plico"
            shutil.copy2(compiled, copy)
            copy.replace(published)
        print(published)
        return
    if mode not in ("dev", "capture"):
        sys.exit("Expected dev, build or capture")
    binary = host(app)
    with tempfile.TemporaryDirectory(dir=OUT) as tmp:
        env = dev_env(app, Path(tmp))
        if mode == "capture":
            env.setdefault("DEOX_PLICO_CAPTURE", str(OUT / "preview.png"))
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
