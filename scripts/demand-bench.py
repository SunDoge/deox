"""Cold Deox builds with 2,000 unreferenced five-line function bodies."""
from pathlib import Path
import os
import statistics
import subprocess
import tempfile
import time

compilers = ["target/release/deox"]
if "DEOX_BASELINE" in os.environ:
    compilers.insert(0, os.environ["DEOX_BASELINE"])

with tempfile.TemporaryDirectory(dir="target") as root:
    directory = Path(root)
    source = directory / "input.dx"
    pages = directory / "pages.dx"
    pages.write_text("".join(
        f"fn page_{i}(x:i32)->i32 {{\n let y=x+{i};\n let z=y*3;\n z+2\n}}\n"
        for i in range(2000)
    ))
    for named in (False, True):
        source.write_text(("import app::pages; " if named else pages.read_text())
                          + "fn main()->i32 {42}")
        for args in [["check"], ["build", "--emit=llvm-ir"], ["build", "-O0"]]:
            for binary in (compilers[-1:] if named else compilers):
                cmd = [binary, *args, source]
                if args[0] == "build":
                    cmd += ["-o", directory / "out"]
                times = []
                for _ in range(10):
                    start = time.perf_counter_ns()
                    subprocess.run(cmd, check=True, capture_output=True)
                    times.append((time.perf_counter_ns() - start) / 1e6)
                if args[-1] == "-O0":
                    assert subprocess.run([directory / "out"]).returncode == 42
                print("named" if named else "bare", *args, binary,
                      f"{statistics.median(times[1:]):.2f} ms")
