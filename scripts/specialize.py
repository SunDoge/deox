"""Interleave two release compilers. Time check only, including process startup."""
from pathlib import Path
from statistics import median
from subprocess import run
from sys import argv
from tempfile import TemporaryDirectory
from time import perf_counter_ns


def measure(path, binaries, rounds=31):
    samples = {exe: [] for exe in binaries}
    for i in range(rounds + 3):
        for exe in (binaries if i % 2 else binaries[::-1]):
            start = perf_counter_ns()
            proc = run([exe, "check", str(path)], capture_output=True, text=True)
            ms = (perf_counter_ns() - start) / 1e6
            if proc.returncode:
                raise RuntimeError(proc.stderr)
            if i >= 3:
                samples[exe].append(ms)
    print(path.name, *(f"{median(samples[exe]):.3f}" for exe in binaries))


def benchmark(before, after):
    print("median ms (31 checks)", before, after)
    for example in ["comptime.dx", "owners.dx"]:
        measure(Path("examples") / example, [before, after])
    with TemporaryDirectory() as tmp:
        for name, count in [("shared", 1), ("distinct", 400)]:
            path = Path(tmp) / f"{name}.dx"
            calls = "".join(f"read(Cell::<[u8;{i % count + 1}]>({i}));\n" for i in range(400))
            path.write_text("struct Cell<T>{n:i32}\nfn read<T>(v:Cell<T>)->i32{v.n}\n"
                            "fn main()->i32{\n" + calls + "42\n}\n")
            measure(path, [before, after])
        path = Path(tmp) / "values.dx"
        calls = "".join(f"add::<comptime {{ twice({i % 4}) }}>({i});\n" for i in range(400))
        path.write_text("comptime fn twice(n:i32)->i32{n*2}\n"
                        "fn add<comptime K:i32>(x:i32)->i32{x+K}\n"
                        "fn main()->i32{\n" + calls + "42\n}\n")
        measure(path, [after])
        run([after, "check", str(path), "--timings"], check=True)


if __name__ == "__main__":
    benchmark(*argv[1:])
