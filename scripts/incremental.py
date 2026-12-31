"""Compare compiler invocations, including a cold object cache and five hits."""
from pathlib import Path
from statistics import median
import platform
import re
import subprocess
import tempfile
import time


def info(*args):
    return subprocess.check_output(args,text=True).splitlines()[0]


print(info("target/release/deox", "--version"), "release", platform.system(), platform.release(), platform.machine())
print(next(s.split(":")[-1].strip() for s in Path("/proc/cpuinfo").read_text().splitlines() if s.startswith("model name")))
print(info("rustc","-V"), info("clang","-dumpmachine"))
print(info("clang","--version"))
print("input mode cache first_ms repeats_ms(5) repeat_median_ms")
ratios = []
for src in sorted(Path("examples").glob("*.dx")) + sorted(Path("tests/run").glob("*.dx")):
    for level in ["-O0","-O2"]:
        with tempfile.TemporaryDirectory(dir="target") as tmp:
            dest = Path(tmp)/"program"
            args = ["target/release/deox","build",str(src),level,"--timings","-o",str(dest)]
            if src.stem == "resources":
                args.append("--test-trace")
            medians = []
            reference = None
            for caching in [False,True]:
                cmd = args + (["--cache-dir",str(Path(tmp)/"cache")] if caching else ["--no-cache"])
                samples = []
                for i in range(6):
                    start = time.perf_counter_ns()
                    build = subprocess.run(cmd, capture_output=True, text=True, check=True)
                    samples.append((time.perf_counter_ns()-start)/1e6)
                    if ("object cache hit" in build.stderr) != (caching and i>0):
                        raise RuntimeError(build.stderr)
                    run = subprocess.run([dest],capture_output=True)
                    if run.returncode != (0 if src.stem in ("hello", "println") else 42):
                        raise RuntimeError(src)
                    log = run.stderr
                    if src.stem == "gui" and level == "-O0":
                        if not re.fullmatch(rb"\[DEBUG\] frame [0-9]+ ns\n", log):
                            raise RuntimeError(log)
                        log = b""
                    result = (dest.read_bytes(),run.stdout,log)
                    if reference is None:
                        reference=result
                    if result != reference:
                        raise RuntimeError(f"output mismatch {src} {level}")
                medians.append(median(samples[1:]))
                print(src.stem,level,"on" if caching else "off",*(f"{v:.3f}" for v in [*samples,medians[-1]]),flush=True)
            ratios.append(1-medians[1]/medians[0])
print(f"median reduction across module/level pairs: {median(ratios):.2%}")
