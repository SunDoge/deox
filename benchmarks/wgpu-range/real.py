"""Build real wgpu with a local editable wgpu-core, offline on Linux."""

import json
import os
import shutil
import subprocess as sp
import tempfile
from pathlib import Path
from time import perf_counter

root = Path(__file__).resolve().parents[2]
cargo, rustc = [
    sp.check_output(["rustup", "which", tool], text=True).strip()
    for tool in ("cargo", "rustc")
]
env = dict(
    os.environ,
    RUSTC=rustc,
    RUSTC_WRAPPER="",
    RUSTC_WORKSPACE_WRAPPER="",
    CARGO_PROFILE_RELEASE_OPT_LEVEL="2",
    CARGO_PROFILE_DEV_DEBUG="0",
    CARGO_PROFILE_DEV_OVERFLOW_CHECKS="false",
)
for key in ("RUSTFLAGS", "CARGO_ENCODED_RUSTFLAGS", "CARGO_INCREMENTAL"):
    env.pop(key, None)
assert len(os.sched_getaffinity(0)) == 4
with tempfile.TemporaryDirectory() as tmp:
    work = Path(tmp)
    home = Path(os.getenv("CARGO_HOME", Path.home() / ".cargo"))
    src = next((home / "registry/src").glob("*/wgpu-core-31.0.1"))
    shutil.copytree(src, work / "core")
    shutil.copyfile(root / "crates/deox-plico/Cargo.lock", work / "Cargo.lock")
    path = work / "core/src/track/range.rs"
    original = path.read_text()
    assert original == Path(__file__).with_name("range.rs").read_text()
    (work / "Cargo.toml").write_text("""[workspace]
[package]
name = "real-wgpu"
edition = "2024"
version = "0.0.0"

[dependencies]
wgpu = { version = "=31.0.1", default-features = false, features = ["std", "dx12", "metal", "vulkan", "wgsl", "webgpu"] }

[patch.crates-io]
wgpu-core = { path = "core" }
""")
    (work / "src").mkdir()
    (work / "src/main.rs").write_text("""
fn main() {
    let instance = wgpu::Instance::default();
    println!("{:?}", instance.poll_all(false));
}
""")

    def run(*args):
        return sp.run(
            [cargo, *args, "--offline"], cwd=work, env=env, check=True, stdout=sp.PIPE
        ).stdout

    tree = run("tree", "--prefix", "none")
    assert b"wgpu-core v31.0.1 (" in tree
    for i in range(3):
        for case in ("first", "repeat", "edit", "release"):
            if case == "edit":
                path.write_text(
                    original.replace(
                        "cur.1 == next.1", "cur.1 == next.1 && num_removed < 1"
                    )
                )
            elif case == "release":
                path.write_text(original)
            start = perf_counter()
            output = run(
                "build",
                "--locked",
                "-j4",
                "--target-dir",
                "out",
                "--message-format=json",
                *(["--release"] if case == "release" else []),
            )
            ms = (perf_counter() - start) * 1000
            built = [
                r["target"]["name"]
                for r in map(json.loads, output.splitlines())
                if r["reason"] == "compiler-artifact" and not r["fresh"]
            ]
            assert ("wgpu_core" in built) == (case != "repeat")
            print(
                json.dumps(
                    {
                        "round": i,
                        "case": case,
                        "ms": ms,
                        "artifacts": len(built),
                        "edited": built if case == "edit" else [],
                    }
                ),
                flush=True,
            )
        shutil.rmtree(work / "out")
