"""Interleave two release drivers. See spec/speed.md for reproduction."""
from pathlib import Path
from statistics import median
from subprocess import run, check_output
from tempfile import TemporaryDirectory
from time import perf_counter_ns
import platform
import sys

drivers = [Path(sys.argv[1]), Path("target/release/deox")]
can_opt_out = ["--no-cache" in check_output([driver, "build", "--help"], text=True) for driver in drivers]
print(platform.system(), platform.release(), platform.machine())
print(next(s for s in Path("/proc/cpuinfo").read_text().splitlines()
           if s.startswith("model name")).split(":")[-1].strip())
for tool in [["rustc", "-V"], ["clang", "--version"], ["ld", "-v"]]:
    print(check_output(tool, text=True).splitlines()[0])


def program(size):
    lines = ["import app::depval;"]
    for i in range(1, size+1):
        left = f"fn_{2*i}(a)" if 2*i <= size else "a"
        right = f"fn_{2*i+1}(x)" if 2*i+1 <= size else "x"
        lines.extend([f"fn fn_{i}(x:i32)->i32 {{", f" let a=x*{i}+1;",
                      f" let b={left};", f" b+{right}", "}"])
    lines.append("fn main()->i32{fn_1(5)+depval::value()}" if size else "fn main()->i32{depval::value()}")
    return "\n".join(lines)


def measure(root, size, mode, opt):
    src = root / "main.dx"
    dep = root / "depval.dx"
    src.write_text(program(size))
    elapsed = [[], []]
    links = [[], []]
    initial = None
    for i in range(8):  # warm-up, then seven fresh processes per driver
        change = i if mode == "edit" else 0
        comment = i if mode == "comment" else 0
        if not i or change or comment:
            dep.write_text(f"// {comment}\npub fn value()->i32{{{42+change}}}")
        reference = None
        for j in [i % 2, 1-i % 2]:
            dest = root / f"app{j}"
            args = [drivers[j], "build", src, opt, "--timings", "-o", dest]
            if mode != "full":
                args.extend(["--cache-dir", root / f"cache{j}"])
            elif can_opt_out[j]:
                args.append("--no-cache")
            start = perf_counter_ns()
            p = run(args, capture_output=True, text=True, check=True)
            ms = (perf_counter_ns()-start)/1e6
            hit = i > 0 and mode in ("repeat", "comment")
            assert ("object cache hit" in p.stderr) == hit, p.stderr
            if j == 1:
                assert ("source + object cache hit" in p.stderr) == (hit and mode == "repeat"), p.stderr
            result = run([dest], capture_output=True)
            if initial is None:
                initial = result.returncode
            assert result.returncode == (initial+change) % 256
            # Different ELF producers may emit different sections and symbols.
            output = (result.returncode, result.stdout, result.stderr)
            if reference is not None:
                assert output == reference, (size, mode, opt, i)
            reference = output
            if i:
                elapsed[j].append(ms)
                links[j].append(float(next(s.split()[1] for s in p.stderr.splitlines()
                                           if s.startswith("link:"))))
    a, b = map(median, elapsed)
    print(size, mode, opt, f"{a:.3f} {b:.3f} {1-b/a:.1%}",
          *(f"{median(v):.3f}" for v in links),
          *(f"{v:.3f}" for group in elapsed for v in group), flush=True)


print("functions mode opt before_ms after_ms reduction link_before_ms link_after_ms before(7) after(7)")
for count in [0, 1000]:
    for level in ["-O0", "-O2"]:
        for case in ["full", "repeat", "comment", "edit"]:
            with TemporaryDirectory(dir="target") as d:
                measure(Path(d), count, case, level)
