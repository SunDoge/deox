"""Compare whole-process Deox builds. Includes tool startup, excludes running the output."""
from pathlib import Path
from collections import defaultdict
import platform
import statistics
import subprocess
import tempfile
import time


def first(*cmd):
    return subprocess.check_output(cmd,text=True).splitlines()[0]


def run(label, flags, src, out):
    args = ["target/release/deox", "build", str(src), "--timings", "-o", str(out), *flags]
    if src.stem == "resources":
        args.append("--test-trace")
    out.unlink(missing_ok=True)
    start = time.perf_counter_ns()
    result = subprocess.run(args, text=True, capture_output=True)
    elapsed = (time.perf_counter_ns() - start) / 1e6
    fallback = "backend fallback" in result.stderr
    if result.returncode:
        if label != "tpde" or "Failed to compile instruction" not in result.stderr or out.exists():
            raise RuntimeError(result.stderr)
        return "unsupported", elapsed
    check = subprocess.run([out], text=True, capture_output=True)
    expected = {
        "resources": "1\n9\n9\n1\n1\n2\n8\n",
        "gui": "Count: 42  Progress: 50.00%  Color: #FFACE0FF\n",
        "println": "Hello, 世界!\nCount: 42 FPS: 59.88\nColor: #FFA090FF (42 frames)\n",
    }.get(src.stem, "")
    if check.returncode != (0 if src.stem == "println" else 42) or check.stdout != expected:
        raise RuntimeError((label, src, check))
    stages = {}
    for line in result.stderr.splitlines():
        if line.endswith(" ms"):
            key, value = line.rsplit(": ", 1)
            stages[key] = float(value[:-3])
    backend = sum(stages.get(k, 0) for k in ["LLVM codegen", "LLVM debug codegen", "TPDE codegen", "link", "LLVM verify + optimize", "TPDE attempt"])
    ratios[label].append(backend / elapsed)
    return ("fallback" if fallback else "ok"), elapsed


print(first("target/release/deox", "--version"), "release", platform.system(),platform.release(),platform.machine())
print(next(s.split(":")[-1].strip() for s in Path("/proc/cpuinfo").read_text().splitlines() if s.startswith("model name")))
print(first("rustc","-V"),first("clang","-dumpmachine"))
print(first("clang","--version"))
print("tpde",first("git","-C","target/tpde-src","rev-parse","HEAD"))
print("input mode result first_ms repeats_ms(5) repeat_median_ms")
ratios = defaultdict(list)
totals = defaultdict(list)
modes = {"llvm0":["-O0"],"llvm2":["-O2"],"tpde":["--backend=tpde"],"auto":["--backend=auto"]}
with tempfile.TemporaryDirectory(dir="target") as tmp:
    for src in sorted(Path("examples").glob("*.dx")) + sorted(Path("tests/run").glob("*.dx")):
        for label, flags in modes.items():
            status, cold = run(label,flags,src,Path(tmp)/"app")
            totals[label].append(status)
            samples = []
            for _ in range(5):
                result, ms = run(label,flags,src,Path(tmp)/"app")
                assert result == status
                samples.append(ms)
            print(src.stem,label,status,*(f"{v:.3f}" for v in [cold,*samples,statistics.median(samples)]),flush=True)
for label, results in totals.items():
    print(label,"modules",len(results),"fallback",results.count("fallback"),
          "unsupported",results.count("unsupported"),
          "median_backend_fraction",f"{statistics.median(ratios[label]):.2%}")
assert "ok" in totals["tpde"]
assert totals["tpde"].count("unsupported")==totals["auto"].count("fallback")
