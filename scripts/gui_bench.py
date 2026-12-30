"""Measure each edit through process exit and verify the program's new output."""
import argparse
from collections import defaultdict
from math import ceil
import os
from pathlib import Path
import platform
import re
from statistics import median
from subprocess import check_output, run
from tempfile import TemporaryDirectory
from time import perf_counter_ns

# Check the output outside the timed process so changing the label or the
# calculation touches a single function without editing a second assertion.
DEOX = "".join(line for line in Path("examples/gui.dx").read_text().splitlines(True)
               if not line.strip().startswith("assert(str::eq("))
RUST = r'''
use std::{fmt::Write, time::{Instant, Duration}, process::ExitCode};
struct State { count:i64, progress:f32, color:u32, label:String }
fn next(state:&mut State, input:&str, delta:Duration) {
    let step = input.trim_ascii().parse::<i64>().unwrap_or(0);
    state.count+=step;
    let t=(delta.as_secs_f32()*4.0).clamp(0.0,1.0);
    state.progress+=(1.0-state.progress)*t;
    state.label.clear();
    write!(&mut state.label,"Count: {}  Progress: {:.2}%  Color: #{:X}",
           state.count,state.progress*100.0,state.color).unwrap();
}
fn main() -> ExitCode {
    let start=Instant::now();
    let mut state=State{count:40, progress:0.0, color:0xfface0ff, label:String::new()};
    next(&mut state," 2 ",Duration::from_millis(125));
    println!("{}",state.label);
    eprintln!("[DEBUG] frame {} ns",start.elapsed().as_nanos());
    ExitCode::from(state.count as u8)
}
'''
MANIFEST = '''[package]
name = "frame"
edition = "2024"
version = "0.0.0"
[[bin]]
name = "frame"
path = "main.rs"
[profile.dev]
debug = 0
incremental = true
[workspace]
'''


def line(*args):
    return check_output(args, text=True).splitlines()[0]


def sample(root, driver, case, index):
    label = f"Items {index}" if case == "label" else "Count"
    delta = index if case == "logic" else 0
    code = RUST if driver == "cargo" else DEOX
    if case == "logic":
        code = code.replace("state.count+=step", f"state.count+=step+{index}i64")
    code = code.replace("Count: ", label + ": ")
    cache = root / (f"cache{index}" if case == "empty" else "cache")
    if driver == "cargo":
        source = root / "main.rs"
        manifest = root / "Cargo.toml"
        if index == 0:
            manifest.write_text(MANIFEST)
        cmd = [cargo, "build", "--manifest-path", manifest, "--offline", "--quiet", "--target-dir", cache]
        exe = cache / "debug/frame"
    else:
        source = root / "main.dx"
        exe = root / "frame"
        cmd = [compilers[driver], "build", source, "-O0", "--cache-dir", cache, "--timings", "-o", exe]
        if driver.endswith("-fn"):
            cmd.append("--function-cache")
    if index == 0 or case in ("label", "logic"):
        source.write_text(code)
    started = perf_counter_ns()
    build = run(cmd, text=True, capture_output=True, env=env)
    built = perf_counter_ns()
    if build.returncode:
        raise RuntimeError((cmd, build.stderr))
    app = run([exe], text=True, capture_output=True)
    ended = perf_counter_ns()
    expected = f"{label}: {42+delta}  Progress: 50.00%  Color: #FFACE0FF\n"
    if (app.returncode != (42 + delta) % 256 or app.stdout != expected or
            not re.fullmatch(r"\[DEBUG\] frame [0-9]+ ns\n", app.stderr)):
        raise RuntimeError((driver, case, index, expected, app))
    match = re.search(r"debug units: (\d+) reused, (\d+) compiled", build.stderr)
    if driver != "cargo":
        hit = "executable cache hit" in build.stderr
        if hit != (case == "unchanged" and index != 0) or not (hit or match):
            raise RuntimeError(build.stderr)
    return ((built - started) / 1e6, (ended - started) / 1e6,
            int(match.group(2)) if match else 0)


def p95(values):
    return sorted(values)[ceil(len(values) * .95) - 1]


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--rounds", type=int, default=21)
    parser.add_argument("--baseline", type=Path, help="optional prior release Deox binary")
    parser.add_argument("--deox", type=Path, default=Path("target/release/deox"))
    parser.add_argument("--rust", action="store_true", help="compare a dependency-free Cargo project")
    args = parser.parse_args()
    if args.rounds < 1:
        parser.error("rounds must be positive")
    compilers = {}
    if args.baseline:
        compilers.update({"before": args.baseline, "before-fn": args.baseline})
    compilers.update({"deox": args.deox, "deox-fn": args.deox})
    env = os.environ.copy()
    print(platform.platform(), "LLVM", line("llvm-config", "--version"))
    print(next(x for x in Path("/proc/cpuinfo").read_text().splitlines() if x.startswith("model name")))
    if args.rust:
        cargo = line("rustup", "which", "cargo")
        rustc = line("rustup", "which", "rustc")
        # Empty wrapper variables can invalidate Cargo's rustc probe cache.
        for name in ("RUSTC_WRAPPER", "RUSTC_WORKSPACE_WRAPPER"):
            env.pop(name, None)
        env.update(RUSTC=rustc, CARGO_CACHE_RUSTC_INFO="1", CARGO_INCREMENTAL="1")
        compilers["cargo"] = cargo
        print(line(cargo, "-V"), line(rustc, "-V"))
    print(f"{args.rounds} fresh processes per row after 2 warmups, milliseconds, -O0")
    print("case driver build_p50 build_p95 build_run_p50 build_run_p95 compiled_units_p50")
    with TemporaryDirectory(dir="target") as tmp:
        for case in ("empty", "unchanged", "label", "logic"):
            order = list(compilers)
            results = defaultdict(list)
            for name in order:
                (Path(tmp) / case / name).mkdir(parents=True)
            for i in range(args.rounds + 2):
                for name in order:
                    entry = sample(Path(tmp) / case / name, name, case, i)
                    if i >= 2:
                        results[name].append(entry)
                order.append(order.pop(0))
            for name in compilers:
                builds, total, units = zip(*results[name])
                print(case, name, *(f"{v:.3f}" for v in (median(builds), p95(builds),
                      median(total), p95(total))), "-" if name == "cargo" else median(units), flush=True)
