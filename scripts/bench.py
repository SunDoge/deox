"""Measure fresh compiler invocations, keeping Pixi and Cargo outside the timer."""
from pathlib import Path
import platform
import statistics
import subprocess
import tempfile
import time


def version(*command):
    return subprocess.check_output(command, text=True).splitlines()[0]


print(version("target/release/deox", "--version"), "(release), examples/pick.dx")
print(platform.system(), platform.release(), platform.machine())
if platform.system() == "Darwin":
    print(version("sysctl", "-n", "machdep.cpu.brand_string"))
elif Path("/proc/cpuinfo").is_file():
    print(next((s.split(":")[-1].strip() for s in Path("/proc/cpuinfo").read_text().splitlines()
                if s.startswith("model name")), platform.machine()))
else:
    print(platform.processor() or platform.machine())
print(version("rustc", "--version"))
print(version("clang", "--version"))
print(version("clang", "-dumpmachine"))
print("mode sample total_ms")
for level in ["-O0", "-O2"]:
    samples = []
    with tempfile.TemporaryDirectory(dir="target") as tmp:
        output = Path(tmp) / "pick"
        for i in range(6):
            start = time.perf_counter_ns()
            subprocess.run(["target/release/deox", "build", "examples/pick.dx",
                            level, "-o", output], check=True)
            elapsed = (time.perf_counter_ns() - start) / 1e6
            if subprocess.run([output]).returncode != 42:
                raise SystemExit("unexpected pick result")
            if i:
                samples.append(elapsed)
            print(level, i or "first", f"{elapsed:.3f}")
    print(level, "repeat_median", f"{statistics.median(samples):.3f}")
