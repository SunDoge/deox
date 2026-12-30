"""Measure complete Deox processes. Exclude Cargo, Pixi and one warm-up."""
from pathlib import Path
from statistics import median
import os
import subprocess
import tempfile
import time

dx = "target/release/deox"
baseline = os.environ.get("DEOX_BASELINE")
drivers = {"zig": [baseline] if baseline else [dx, "--zig", "zig"], "llvm": [dx]}
original = Path("examples/owners.dx").read_text()


def build(driver, args, output):
    exe, *extra = drivers[driver]
    start = time.perf_counter_ns()
    run = subprocess.run([exe, "build", *extra, *args, "--timings", "-o", output],
                         check=True, stderr=subprocess.PIPE, text=True)
    ms = (time.perf_counter_ns() - start) / 1e6
    assert output.read_bytes().startswith(b"\0asm")
    if driver == "llvm":
        assert "LLVM wasm + LLD" in run.stderr or "Wasm module cache hit" in run.stderr, run.stderr
    return ms


print("target opt driver full_ms hit_ms edit_ms")
with tempfile.TemporaryDirectory(dir="target") as tmp:
    root = Path(tmp)
    source = root / "owners.dx"
    output = root / "owners.wasm"
    for target in ["wasm32-wasi", "wasm32-freestanding"]:
        body = original
        if target == "wasm32-freestanding":
            body = body.replace("fn main()", "#[export] fn answer()")
        for level in ["-O0", "-O2", "-Oz"]:
            full = [source, "--target", target, level]
            cached = full + ["--cache-dir", root / (target + level)]
            samples = {driver: [[], [], []] for driver in drivers}
            source.write_text(body)
            for driver in drivers:
                build(driver, cached, output)
            for i in range(9):
                for driver in drivers:
                    samples[driver][0].append(build(driver, full, output))
                    samples[driver][1].append(build(driver, cached, output))
                source.write_text(body.replace("make(40)", f"make({50+i})"))
                for driver in drivers:
                    samples[driver][2].append(build(driver, cached, output))
            for driver, runs in samples.items():
                print(target, level, driver, *(f"{median(r):.2f}" for r in runs), flush=True)
