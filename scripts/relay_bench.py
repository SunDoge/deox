"""Time fresh Debug builds from isolated source trees, with a prepared Rust host."""

import os
import statistics
import subprocess
import sys
import tempfile
import time
from pathlib import Path

from plico_native import ROOT

APP = ROOT / "examples/relay"
CMD = [sys.executable, "-B", ROOT / "scripts/relay.py", "--build-only"]


def build(source, marker, env):
    start = time.perf_counter()
    path = subprocess.check_output([*CMD, "--source", source], env=env, text=True)
    ms = (time.perf_counter() - start) * 1000
    binary = Path(path.strip())
    if marker.encode() not in binary.read_bytes():
        raise RuntimeError("linked executable did not include the edited label")
    return ms


def main():
    src = (APP / "src/main.dx").read_text()
    subprocess.run(CMD, check=True)
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp)
        env = os.environ.copy()
        samples = {k: [] for k in ("empty", "relocated", "edit", "same")}
        try:
            for i in range(7):
                env["XDG_CACHE_HOME"] = str(root / f"cache-{i}")
                marker = f"Relay sample {i}"
                for kind in ("empty", "relocated"):
                    folder = root / f"{kind}-{i}"
                    folder.mkdir()
                    (folder / "deox.toml").write_text("[dependencies]\n")
                    source = folder / "main.dx"
                    source.write_text(src.replace("Service health", marker))
                    samples[kind].append(build(source, marker, env))
                marker = f"Relay edited {i}"
                source.write_text(src.replace("Service health", marker))
                for kind in ("edit", "same"):
                    samples[kind].append(build(source, marker, env))
        finally:
            subprocess.run(CMD, check=True)
        for kind, values in samples.items():
            print(
                f"{kind}: {statistics.median(values):.2f} ms median ({min(values):.2f}–{max(values):.2f} ms)"
            )


if __name__ == "__main__":
    main()
