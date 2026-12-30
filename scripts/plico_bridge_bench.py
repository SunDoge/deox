"""Time isolated native Deox edits against a prebuilt Plico SDK on Linux."""
import os
from pathlib import Path
import re
from statistics import median
import subprocess as sp
import tempfile
from time import perf_counter_ns

from plico import prepare
from plico_native import ROOT

EXAMPLE = ROOT / "examples/bridge/plico"
BIN = ROOT / "target/release"


def tool(name):
    return sp.check_output(["rustup", "which", name], text=True).strip()


def timed(args, **kwargs):
    start = perf_counter_ns()
    result = sp.run(args, text=True, capture_output=True, **kwargs)
    elapsed = (perf_counter_ns() - start) / 1e6
    if result.returncode:
        raise SystemExit(result.stdout + result.stderr)
    return elapsed, result.stderr


def measure(work):
    # Empty Cargo target, registry already fetched, no wrapper or remote cache.
    cargo = work / "cargo"
    env = dict(os.environ, RUSTC=tool("rustc"), RUSTC_WRAPPER="", RUSTC_WORKSPACE_WRAPPER="")
    print(sp.check_output([env["RUSTC"], "--version"], text=True).strip())
    elapsed, _ = timed([tool("cargo"), "build", "--locked", "--offline", "--lib",
                        "--manifest-path", EXAMPLE / "Cargo.toml", "--target-dir", cargo], env=env)
    print(f"Cold Rust SDK (both .so and .a) {elapsed / 1000:.3f} s")
    lib = cargo / "debug/libcontrols"
    gen = [BIN / "deox-bindgen", lib.with_suffix(".so"), "-o", work / "controls"]
    elapsed, _ = timed(gen)
    print(f"Generate Deox package {elapsed:.2f} ms")
    src = work / "app/src/main.dx"
    src.parent.mkdir(parents=True)
    (work / "app/deox.toml").write_text('[dependencies]\ncontrols={path="../controls"}\n')
    original = (EXAMPLE / "client.dx").read_text()
    assert original.count("    count\n}") == 1
    font = sp.check_output(["pkg-config", "--variable=libdir", "fontconfig"], text=True).strip()
    exe = work / "client"
    for suffix in [".so", ".a"]:
        cmd = [BIN / "deox", "build", src, "--link", lib.with_suffix(suffix),
               "--function-cache", "--timings", "-o", exe]
        if suffix == ".a":
            cmd.extend(["--link", Path(font) / "libfontconfig.so"])
        samples = {"empty": [], "edit": [], "unchanged": []}
        units = set()
        for i in range(8):
            cache = work / f"cache{suffix}-{i}"
            delta = i + 1
            edited = original.replace("    count\n}", f"    count+{delta}\n}}")
            for kind, text, status in [("empty", original, 42),
                                       ("edit", edited, 42 + delta),
                                       ("unchanged", None, 42 + delta)]:
                if text is not None:
                    src.write_text(text)
                elapsed, logs = timed([*cmd, "--cache-dir", cache])
                if sp.run([exe]).returncode != status:
                    raise SystemExit(f"{kind} produced an incorrect executable")
                if kind == "edit":
                    counts = re.search(r"debug units: (\d+) reused, (\d+) compiled", logs)
                    if not counts or int(counts[1]) == 0 or int(counts[2]) != 1:
                        raise SystemExit(logs)
                    units.add(counts.group(0))
                if kind == "unchanged" and "source + object cache hit" not in logs:
                    raise SystemExit(logs)
                if i:  # Discard the warm-up round, including its cache.
                    samples[kind].append(elapsed)
        print(suffix, *sorted(units))
        for kind, times in samples.items():
            print(f"{kind:>10}: {median(times):.2f} ms median", [round(t, 2) for t in times])


if __name__ == "__main__":
    prepare(True)
    with tempfile.TemporaryDirectory(dir=ROOT / "target/plico") as folder:
        measure(Path(folder))
