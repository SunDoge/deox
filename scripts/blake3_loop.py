"""Measure a fresh Deox test process after each edit to std::blake3."""

import math
import os
import re
import shutil
import statistics
import subprocess
import tempfile
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
ROUNDS = 21


def run():
    os.chdir(ROOT)
    if "DEOX" not in os.environ and not Path("target/release/deox").is_file():
        subprocess.run(
            ["cargo", "build", "--release", "--locked", "--bin", "deox"], check=True
        )
    compiler = os.environ.get("DEOX", "target/release/deox")
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp)
        std = root / "lib"
        std.mkdir()
        for file in (ROOT / "lib").glob("*.dx"):
            shutil.copyfile(file, std / file.name)
        test = root / "tests.dx"
        shutil.copyfile(ROOT / "tests/std/blake3.dx", test)
        source = std / "blake3.dx"
        original = source.read_text()
        cmd = [compiler, "test", test, "--std-dir", std, "--timings"]
        env = os.environ.copy()
        samples = {kind: [] for kind in ("empty", "edit", "same", "no-cache")}
        units = set()

        def measure(kind, broken=False):
            args = cmd + (["--no-cache"] if kind == "no-cache" else [])
            start = time.perf_counter_ns()
            result = subprocess.run(
                args, check=False, env=env, text=True, capture_output=True
            )
            elapsed = (time.perf_counter_ns() - start) / 1e6
            log = result.stdout + result.stderr
            if broken:
                if result.returncode == 0 or "short_inputs" not in log:
                    raise RuntimeError(
                        "the deliberately broken hex formatter was not caught"
                    )
                return
            if result.returncode or "4 passed, 0 failed" not in log:
                raise RuntimeError(log)
            if kind == "edit":
                if "source + object cache hit" in log:
                    raise RuntimeError("edit was ignored")
                match = re.search(r"debug units: (\d+) reused, (\d+) compiled", log)
                if match:
                    units.add(match.group())
            if kind == "same" and "source + object cache hit" not in log:
                raise RuntimeError(log)
            samples[kind].append(elapsed)

        # Each round starts with a private empty cache. Keep the input data
        # and expected digests unchanged while varying the copy batch size.
        sites = re.findall(r"let\s+mut\s+n\s*=\s*64usize\s*-\s*self\.used;", original)
        if len(sites) != 1:
            raise RuntimeError("update benchmark edit site no longer matches")
        anchor = sites[0]
        for i in range(ROUNDS):
            env["XDG_CACHE_HOME"] = str(root / f"cache-{i}")
            source.write_text(original)
            measure("empty")
            cap = 17 + i
            source.write_text(
                original.replace(
                    anchor, anchor + f"\n            if n>{cap} {{n={cap};}}"
                )
            )
            measure("edit")
            measure("same")
            measure("no-cache")
        source.write_text(original.replace("0123456789abcdef", "0123456789abcde0"))
        measure("edit", broken=True)
        for kind, values in samples.items():
            p95 = sorted(values)[math.ceil(0.95 * len(values)) - 1]
            print(
                f"{kind:9} median {statistics.median(values):6.2f} ms  p95 {p95:6.2f} ms"
            )
        print(*sorted(units), sep="\n")


if __name__ == "__main__":
    run()
