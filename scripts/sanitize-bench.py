"""Compare normal builds with optional instrumentation. Run inside Pixi."""
import argparse
from pathlib import Path
from statistics import median
from subprocess import run, check_output
from tempfile import TemporaryDirectory
from time import perf_counter_ns

parser = argparse.ArgumentParser()
parser.add_argument("--before", help="optional previous release compiler")
args = parser.parse_args()
compiler = "target/release/deox"
modes = [("normal", compiler, []), ("address", compiler, ["--sanitize=address"]),
         ("lifetime", compiler, ["--sanitize=lifetime"]), ("all", compiler, ["--sanitize=all"])]
if args.before:
    modes.insert(0, ("before", args.before, []))

def timed(command, status):
    start = perf_counter_ns()
    result = run(command)
    elapsed = (perf_counter_ns() - start) / 1e6
    if result.returncode != status:
        raise SystemExit(f"{command} returned {result.returncode}")
    return elapsed

with TemporaryDirectory(dir="target") as tmp:
    source = Path(tmp) / "loop.dx"
    source.write_text("""import std::memory as mem;
fn main()->i32{
    let mut v=mem::vec::<i32>();
    let mut i=0;
    while i<100000 {
        (&mut v).push(i);
        i=i+1;
    }
    let data=(&v).as_slice();
    let mut sum=0;
    i=0;
    while i<100000 {
        sum=sum+data[usize(i)];
        i=i+1;
    }
    assert(sum==704982704);
    42
}
""")
    if args.before:
        def ir(exe):
            return check_output([exe, "build", source, "--emit=llvm-ir"])
        assert ir(args.before) == ir(compiler)
    print("opt mode build_ms run_ms")
    for opt in ["-O0", "-O2"]:
        builds = {name: [] for name, _, _ in modes}
        for iteration in range(8):
            for name, exe, flags in modes:
                out = Path(tmp) / name
                ms = timed([exe, "build", source, opt, *flags, "-o", out], 0)
                if iteration:
                    builds[name].append(ms)
        for name, _, _ in modes:
            times = [timed([Path(tmp) / name], 42) for _ in range(12)]
            print(opt, name, f"{median(builds[name]):.3f}", f"{median(times[1:]):.3f}", flush=True)
