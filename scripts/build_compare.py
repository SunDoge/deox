"""Wall-clock comparison of single-file builds. Run inside Pixi from repo root."""
import argparse
import platform
import statistics
import subprocess
import tempfile
import time
from pathlib import Path

PICK = """fn pick(flag:bool,a:i32,b:i32)->i32{if flag{a}else{b}}
fn main()->std::process::ExitCode{let mut x=40;x=x+2;std::process::ExitCode::from(pick(x==42,x,1) as u8)}"""
OWNERS = """struct Record{value:i32}
fn make(value:i32)->Record{Record{value}}
fn main()->std::process::ExitCode{let mut items=Vec::new();let owner=Box::new(make(40));items.push(owner);
let view=items.as_slice();let first=&view[0];let mut text=String::new();
text.push_str("Deox");text.push_str("语言");assert!(text.len()==10);
std::process::ExitCode::from((first.value+2) as u8)}"""


def generic(rust):
    size = "std::mem::size_of::<T>() as i32" if rust else "size_of::<T>()"
    start = f"fn size<T>()->i32{{{size}}}\n"
    main = "fn main()->std::process::ExitCode{" if rust else "fn main()->i32{"
    calls = "".join(f"x=x+size::<[u8;{i}]>();\n" for i in range(1, 401))
    end = "std::process::ExitCode::from((x-80158) as u8)" if rust else "x-80158"
    return start + main + "let mut x=0;\n" + calls + end + "}\n"


def dynamic(rust, delta):
    # Keep the chain live with a runtime input. Each edit changes just fn_100.
    functions = "".join(f"fn fn_{i}(x:i32)->i32{{x+{delta if i == 100 else 1}}}\n"
                        for i in range(400))
    calls = "".join(f"x=fn_{i}(x);\n" for i in range(400))
    if rust:
        main = "fn main()->std::process::ExitCode{let pid=std::process::id() as i32;"
        end = "std::process::ExitCode::from((x-pid-358) as u8)"
    else:
        main = "extern fn getpid()->i32;fn main()->i32{let pid=getpid();"
        end = "x-pid-358"
    return functions + main + "let mut x=pid;\n" + calls + end + "}\n"


def compare(root, compilers, case, mode, rounds):
    folder = root / (case + mode)
    folder.mkdir()
    dx, rs = folder / "main.dx", folder / "main.rs"
    if case == "dynamic":
        dx.write_text(dynamic(False, 1))
        rs.write_text(dynamic(True, 1))
    elif case == "generic":
        dx.write_text(generic(False))
        rs.write_text(generic(True))
    else:
        dx.write_bytes(Path(f"examples/{case}.dx").read_bytes())
        rs.write_text(PICK if case == "pick" else OWNERS)
    if mode == "O0":
        ir = [subprocess.check_output([exe, "build", dx, "--emit=llvm-ir"])
              for exe in compilers[:2]]
        print(case, "LLVM IR bytes", *(len(code) for code in ir))
        for exe in compilers[:2]:
            times = {"codegen": [], "link": []}
            for i in range(rounds + 2):
                proc = subprocess.run([exe, "build", dx, "--timings", "-o", folder / "stage"],
                                      capture_output=True, text=True, check=True)
                if i < 2:
                    continue
                for line in proc.stderr.splitlines():
                    stage, _, ms = line.partition(": ")
                    if stage in ("LLVM codegen", "LLVM debug codegen", "link"):
                        times[stage.split()[-1]].append(float(ms.split()[0]))
            print(case, exe, "O0 stage ms", *(f"{key}={statistics.median(v):.3f}"
                                               for key, v in times.items()))
    samples = [[] for _ in compilers]
    opt = "2" if mode == "O2" else "0"
    for iteration in range(rounds + 2):
        if mode == "edit":
            dx.write_text(dynamic(False, iteration + 1))
            rs.write_text(dynamic(True, iteration + 1))
        for j in range(3):
            i = (iteration + j) % 3
            out = folder / f"out{i}"
            cache = folder / f"cache{i}"
            if i == 2:
                cmd = [compilers[i], rs, "-Copt-level=" + opt]
                if mode in ("warm", "edit"):
                    cmd.append("-Cincremental=" + str(cache))
            else:
                cmd = [compilers[i], "build", dx, "-O" + opt]
                if mode in ("warm", "edit"):
                    cmd.extend(["--cache-dir", cache])
            cmd.extend(["-o", out])
            start = time.perf_counter_ns()
            proc = subprocess.run(cmd, capture_output=True, text=True)
            elapsed = (time.perf_counter_ns() - start) / 1e6
            if proc.returncode:
                raise RuntimeError((cmd, proc.stderr))
            expected = 42 + (iteration if mode == "edit" else 0)
            if subprocess.run([out]).returncode != expected:
                raise RuntimeError((cmd, expected))
            if iteration >= 2:
                samples[i].append(elapsed)
    old, new, rust = map(statistics.median, samples)
    print(f"{case:10} {mode:5} {old:8.3f} {new:8.3f} {rust:8.3f} "
          f"{old/new:6.2f}x {rust/new:6.2f}x", flush=True)


if __name__ == "__main__":
    args = argparse.ArgumentParser()
    args.add_argument("baseline")
    args.add_argument("--after", default="target/release/deox")
    args.add_argument("--rustc", required=True, help="actual rustc, not a shim")
    args.add_argument("--rounds", type=int, default=11)
    opts = args.parse_args()
    print(platform.platform())
    print(next(s for s in Path("/proc/cpuinfo").read_text().splitlines() if s.startswith("model name")))
    print(subprocess.check_output([opts.rustc, "-Vv"], text=True).strip())
    print("Pixi LLVM", subprocess.check_output(["llvm-config", "--version"], text=True).strip())
    print("Median ms,", opts.rounds, "rounds after 2 warmups")
    print("case       mode    before    after    rustc  old/new rust/new")
    with tempfile.TemporaryDirectory(dir="target") as tmp:
        for case in ("pick", "owners", "generic", "dynamic"):
            for mode in ["O0", "O2", "warm"] + (["edit"] if case == "dynamic" else []):
                compare(Path(tmp), [opts.baseline, opts.after, opts.rustc], case, mode, opts.rounds)
