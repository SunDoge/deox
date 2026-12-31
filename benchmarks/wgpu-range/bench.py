"""Compare the actual wgpu range tracker and the Deox u32 port on Linux."""

import argparse
import hashlib
import json
import os
import platform
import random
import re
import shutil
import subprocess as sp
import sys
import tempfile
from dataclasses import replace
from pathlib import Path
from statistics import median
from time import perf_counter_ns

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
UPSTREAM = "0d5eb597e39be562fabaefed2a200b2e5654e005344c2c88ddefeef6c595e6ec"
sys.path.insert(0, str(ROOT / "scripts"))
import graphics_scale as graphics

WIDTHS = (1, 8, 64)


def timed(cmd, root, env, data=b""):
    start = perf_counter_ns()
    p = sp.run(cmd, cwd=root, env=env, capture_output=True, input=data, check=False)
    ms = (perf_counter_ns() - start) / 1e6
    if p.returncode:
        raise RuntimeError((cmd, p.stderr.decode(errors="replace"), p.returncode))
    return ms, p.stdout, p.stderr.decode()


def source(root, rust, edit):
    # Change policy inside the tracker, not the executable's entry point.
    name = "range.rs" if rust else "range.dx"
    text = (HERE / name).read_text()
    if edit:
        before, extra = (
            ("cur.1 == next.1", " && num_removed < 1")
            if rust
            else ("data[last].state == next.state", " && i - last == 1")
        )
        assert text.count(before) == 1
        text = text.replace(before, before + extra)
    (root / name).write_text(text)


def prepare(root, rust, size):
    root.mkdir()
    for name in ["main.rs", "Cargo.lock", "Cargo.toml"] if rust else ["main.dx"]:
        shutil.copyfile(HERE / name, root / name)
    source(root, rust, False)
    if size == "module":
        return
    shape = replace(graphics.SIZES[size], dense=True)
    _, imports, calls = graphics.project(root, shape, rust)
    main = root / ("main.rs" if rust else "main.dx")
    text = main.read_text()
    # Every 128 updates the full graphics pipeline determines the next selector.
    # Keep crate-level declarations before the Rust harness and Deox imports first.
    before = "for _ in 0..steps {" if rust else "for i in 0..steps {"
    seed = "x as i32" if rust else "i32(x)"
    word = "pipeline(x) as u32" if rust else "u32(pipeline(x))"
    body = f"for i in 0..steps {{\n        if i % 128 == 0 {{ x = {word}; }}"
    assert text.count(before) == 1
    text = text.replace(before, body)
    main.write_text(
        "\n".join(
            [
                *imports,
                text,
                "fn pipeline(x:u32)->i32 {",
                f"    let mut n={seed};",
                *calls,
                "    n",
                "}",
                "",
            ]
        )
    )


def run(args, work):
    if hashlib.sha256((HERE / "range.rs").read_bytes()).hexdigest() != UPSTREAM:
        raise ValueError("unexpected wgpu-core 31.0.1 source")
    cargo, rustc = [
        sp.check_output(["rustup", "which", k], text=True).strip()
        for k in ("cargo", "rustc")
    ]
    env = dict(
        os.environ,
        RUSTC=rustc,
        CARGO_PROFILE_DEV_DEBUG="0",
        CARGO_PROFILE_DEV_OVERFLOW_CHECKS="false",
        CARGO_PROFILE_RELEASE_OPT_LEVEL="2",
    )
    for k in (
        "RUSTC_WRAPPER",
        "RUSTC_WORKSPACE_WRAPPER",
        "RUSTFLAGS",
        "CARGO_ENCODED_RUSTFLAGS",
        "CARGO_TARGET_DIR",
    ):
        env.pop(k, None)
    dx = {"deox": args.deox.resolve()}
    if args.dist:
        dx["dist"] = args.dist.resolve()
    drivers = [*dx, "rustc"]
    if args.before:
        # Use the same Rust oracle, but time two versions of Deox.
        dx["before"] = args.before.resolve()
        drivers = ["before", "deox"]
    elif args.size == "module":
        drivers.append("cargo")
    report = {
        "size": args.size,
        "affinity": sorted(os.sched_getaffinity(0)),
        "platform": platform.platform(),
        "cpus": len(os.sched_getaffinity(0)),
        "rust": sp.check_output([rustc, "-vV"], text=True),
        "rounds": args.rounds,
        "deox": {k: hashlib.sha256(p.read_bytes()).hexdigest() for k, p in dx.items()},
    }
    base = [cargo, "build", "--offline", "--locked", "--target-dir", "out"]
    deps = work / "deps"
    prepare(deps, True, args.size)
    libs = {}
    for opt in (0, 2):
        cmd = base + ["-p", "smallvec", "--message-format=json"]
        if opt:
            cmd.append("--release")
        output = timed(cmd, deps, env)[1]
        (libs[opt],) = [
            file
            for line in output.splitlines()
            for file in json.loads(line).get("filenames", [])
            if file.endswith(".rlib")
        ]

    def build(root, driver, opt, incremental):
        binary = root / "app"
        settings = env
        if driver in dx:
            cmd = [
                dx[driver],
                "build",
                "main.dx",
                f"-O{opt}",
                "-o",
                binary,
                "--timings",
            ]
            if not incremental:
                cmd.append("--no-cache")
            settings = dict(env, XDG_CACHE_HOME=str(root / "cache"))
        elif driver == "rustc":
            cmd = [
                rustc,
                "--edition=2024",
                "main.rs",
                "--extern",
                f"smallvec={libs[opt]}",
                "-Cdebuginfo=0",
                "-Coverflow-checks=off",
                f"-Copt-level={opt}",
                "-o",
                binary,
            ]
            if incremental:
                cmd.append("-Cincremental=cache")
        else:
            cmd = base + ["--quiet"] + (["--release"] if opt else [])
            settings = dict(env, CARGO_INCREMENTAL=str(int(incremental)))
            binary = root / "out" / ("release" if opt else "debug") / "range"
        ms, _, log = timed(cmd, root, settings)
        return binary, {"ms": ms, "log": log}

    def execute(binary, seed, width, blocks):
        ms, output, _ = timed(
            [binary], binary.parent, env, bytes((seed, width, blocks))
        )
        return ms, output

    # The upstream implementation is the oracle. Check every isolated segment,
    # every clipped query and the entire partition after each operation.
    reference = {}
    for edit in (False, True):
        source(deps, True, edit)
        oracle, _ = build(deps, "rustc", 2, False)
        for seed in range(32):
            for width in WIDTHS:
                reference[edit, seed, width] = execute(oracle, seed, width, 0)[1]
    assert any(reference[False, i, 1] != reference[True, i, 1] for i in range(32))
    print("oracle ready", flush=True)
    results = {
        key: {name: [] for name in drivers}
        for key in ("cold-O0", "first", "repeat", "edit", "cold-O2")
    }
    rng = random.Random(31)
    order = drivers.copy()
    executables = {}
    for i in range(args.rounds + 1):
        for mode in ("cold-O0", "first", "cold-O2"):
            rng.shuffle(order)
            for driver in order:
                opt = 2 if mode == "cold-O2" else 0
                inc = mode == "first"
                root = work / f"{i}-{mode}-{driver}"
                rust = driver not in dx
                prepare(root, rust, args.size)
                for case in [mode, "repeat", "edit"] if inc else [mode]:
                    edited = case == "edit"
                    if edited:
                        source(root, rust, True)
                    binary, row = build(root, driver, opt, inc)
                    if driver in dx and inc:
                        if case == "repeat":
                            assert "source + object cache hit" in row["log"], row
                        if edited:
                            if args.before:
                                row["frontend_bytes"] = sum(
                                    f.stat().st_size
                                    for f in (root / "cache").rglob("*.dxm")
                                )
                                if driver == "deox":
                                    assert row["frontend_bytes"] > 0 and re.search(
                                        r"frontend cache: .*?, 1 checked; \d+ MIR reused, 1 lowered\b",
                                        row["log"],
                                    ), row
                            assert re.search(
                                r"debug units: [1-9]\d* reused, [1-9]\d* compiled",
                                row["log"],
                            ), row
                    if i:
                        results[case][driver].append(row)
                    for seed in range(32) if not i and driver in dx else [i % 32]:
                        for width in WIDTHS:
                            actual = execute(binary, seed, width, 0)[1]
                            if actual != reference[edited, seed, width]:
                                raise ValueError((driver, case, seed, width))
                if opt and i == args.rounds:
                    executables[driver] = binary
                else:
                    shutil.rmtree(root)
        print("build round", i, flush=True)
    report["build"] = results
    runtime = {}
    for width in WIDTHS:
        samples = runtime[str(width)] = {k: [] for k in drivers}
        for i in range(args.runs + 1):
            rng.shuffle(order)
            checks = set()
            for driver in order:
                ms, checksum = execute(executables[driver], (37 + i) % 256, width, 128)
                if len(checksum) != 4:
                    raise ValueError(checksum)
                checks.add(checksum)
                if i:
                    samples[driver].append({"ms": ms, "checksum": checksum.hex()})
            if len(checks) != 1:
                raise ValueError((width, i, checks))
    report["runtime"] = runtime
    report["runs"] = args.runs
    print("milliseconds", *drivers)
    for label, values in {**results, **runtime}.items():
        print(label, *(round(median(r["ms"] for r in values[k]), 3) for k in drivers))
    args.out.parent.mkdir(parents=True, exist_ok=True)
    args.out.write_text(json.dumps(report, indent=2) + "\n")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--size", choices=["module", *graphics.SIZES], default="all")
    parser.add_argument("--rounds", type=int, default=3)
    parser.add_argument("--runs", type=int, default=7)
    parser.add_argument("--deox", type=Path, default=ROOT / "target/release/deox")
    comparison = parser.add_mutually_exclusive_group()
    comparison.add_argument("--dist", type=Path)
    comparison.add_argument(
        "--before",
        type=Path,
        help="compare against a previous Deox compiler and verify incremental frontend hits",
    )
    parser.add_argument("--out", type=Path, default=ROOT / "target/wgpu-range.json")
    args = parser.parse_args()
    cores = sorted(os.sched_getaffinity(0))[:4]
    os.sched_setaffinity(0, cores)
    os.environ["CARGO_BUILD_JOBS"] = str(len(cores))
    if min(args.rounds, args.runs) < 1:
        parser.error("positive sample counts required")
    with tempfile.TemporaryDirectory(prefix="wgpu-range-") as tmp:
        run(args, Path(tmp))
