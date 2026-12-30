"""Measure fresh native build processes, verifying their outputs outside the timer."""
import argparse
import hashlib
import json
import math
import os
from pathlib import Path
import re
import shutil
from statistics import median
import subprocess as sp
import sys
import tempfile
import time

# Use the current checkout as the subject so the same harness can time an older revision.
ROOT = Path.cwd()
OUT = ROOT / "target/plico"


def measure(cmd, env):
    start = time.perf_counter_ns()
    result = sp.run(cmd, env=env, capture_output=True, text=True)
    elapsed = (time.perf_counter_ns() - start) / 1e6
    if result.returncode:
        raise RuntimeError((cmd, result.stdout, result.stderr))
    return elapsed, result


def functions(root, env, args):
    count = args.functions
    prefix = "extern fn getpid()->i32;" + "".join(
        f"fn step{i}(x:i32)->i32{{x+1}}\n" for i in range(count))
    # Runtime input keeps every call live. The exit code checks the changed callee.
    source = prefix + "fn main()->i32{let p=getpid();let mut n=p;\n" + "".join(
        f"n=step{i}(n);\n" for i in range(count)) + f"n-p-{count-42}" + "}"
    edited = f"step{count//2}(x:i32)->i32{{x+1}}"
    src, exe = root / "main.dx", root / "program"
    step = 1
    for case in ("empty", "edit", "same"):
        for j in range(args.rounds + 2):
            if case == "empty":
                src.write_text(source)
            elif case == "edit":
                step = 2 + j
                src.write_text(source.replace(edited, edited.replace("+1", f"+{step}")))
            cache = root / (f"once{j}" if case == "empty" else "objects")
            cmd = [env["DEOX"], "build", src, "--cache-dir", cache, "--timings", "-o", exe]
            if not args.groups:
                cmd.append("--function-cache")
            ms, build = measure(cmd, env)
            result = sp.run([exe], capture_output=True)
            if result.returncode != (41 + step) % 256:
                raise RuntimeError((result, build.stderr))
            if j < 2:
                continue
            units = re.search(r"debug units: (\d+) reused, (\d+) compiled", build.stderr)
            if case == "same":
                if "source + object cache hit" not in build.stderr:
                    raise RuntimeError(build.stderr)
            elif not units or (not args.groups and tuple(map(int, units.groups())) != (
                    (count, 1) if case == "edit" else (0, count + 1))):
                raise RuntimeError(build.stderr)
            yield dict(case=case, ms=ms, units=units[0] if units else "source hit", log=build.stderr)


def preview_frame(exe, root, env, title, step):
    png = root / "capture.png"
    png.unlink(missing_ok=True)
    params = dict(env, DEOX_PLICO_CAPTURE=str(png), DEOX_PLICO_TRACE="1",
                  DEOX_PLICO_STATE='{"local_a":42}',
                  DEOX_PLICO_SCENARIO=str(ROOT / "examples/plico/clicks.json"))
    result = sp.run([exe], env=params, check=True, text=True, capture_output=True)
    frames = [json.loads(line.partition(" ")[2]) for line in result.stdout.splitlines()
              if line.startswith("PLICO_DECLARED ")]
    if not png.is_file() or not frames or frames[-1][0] != title or frames[-1][2] != str(42 + step):
        raise RuntimeError((result.stdout, step, title))


def plico(root, env, args):
    shutil.copytree(ROOT / "examples/plico", root / "app")
    shutil.copytree(ROOT / "packages/plico", root / "plico")
    (root / "app/deox.toml").write_text('[dependencies]\nplico={path="../plico"}\n')
    src = root / "app/src/main.dx"
    source = src.read_text()
    if args.pixi:
        cmd = ["pixi", "run", "plico-build", src]
        env.pop("DEOX", None)
    else:
        cmd = [sys.executable, "-B", "scripts/plico.py", "build", src]
    if args.mode == "preview":
        cmd.append("--preview")
    if not args.legacy:
        cmd.extend(["--out-dir", root / "bin"])
    title, step, last = "Counters", 1, None
    for j in range(args.rounds + 2):
        cases = ("label", "logic", "same")
        for case in (("initial",) + cases if j == 0 else cases):
            if case == "label":
                title = f"Counter {100+j}"
            if case == "logic":
                step += 1
            if case != "same":
                src.write_text(source.replace('"Counters"', f'"{title}"').replace(
                    "return value + 1", f"return value + {step}"))
            ms, build = measure(cmd, env)
            exe = Path(build.stdout.strip().splitlines()[-1])
            if args.mode == "preview":
                preview_frame(exe, root, env, title, step)
            else:
                # LLVM may lower a short title to multiple immediates at -O2.
                # Check binary changes here. plico-check exercises native clicks.
                with exe.open("rb") as program:
                    digest = hashlib.file_digest(program, "sha256").digest()
                if (last == digest) != (case == "same"):
                    raise RuntimeError((case, title, build.stderr))
                last = digest
            if j >= 2 or case == "initial":
                yield dict(case=case, ms=ms, log=build.stderr)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("mode", choices=["preview", "release", "scalar"])
    parser.add_argument("--rounds", type=int, default=11)
    parser.add_argument("--functions", type=int, default=1000)
    parser.add_argument("--groups", action="store_true", help="use grouped scalar codegen")
    parser.add_argument("--pixi", action="store_true",
                        help="time the full pixi run plico-build command with automatic compiler checks")
    parser.add_argument("--legacy", action="store_true",
                        help="benchmark old Plico scripts in a disposable checkout without --out-dir")
    parser.add_argument("--out", type=Path, help="write every sample and build log here")
    args = parser.parse_args()
    if args.rounds < 1 or not 42 <= args.functions <= 4095:
        parser.error("expected at least one round and 42 to 4095 functions")
    if args.groups and args.mode != "scalar":
        parser.error("--groups requires scalar")
    if args.pixi and args.mode == "scalar":
        parser.error("--pixi requires preview or release")
    env = dict(os.environ, DEOX=str(Path(os.getenv("DEOX", "target/release/deox")).resolve()))
    for k in ("WAYLAND_DISPLAY", "WAYLAND_SOCKET", "DEOX_PLICO_SCENARIO",
              "DEOX_PLICO_STATE", "DEOX_PLICO_CAPTURE"):
        env.pop(k, None)
    software = Path("/usr/share/vulkan/icd.d/lvp_icd.json")
    if software.is_file():
        env.setdefault("VK_DRIVER_FILES", str(software))
    OUT.mkdir(exist_ok=True, parents=True)
    with tempfile.TemporaryDirectory(dir=OUT if args.mode != "scalar" else ROOT / "target") as tmp:
        run = functions if args.mode == "scalar" else plico
        try:
            samples = list(run(Path(tmp), env, args))
        finally:
            if args.mode != "scalar" and not args.legacy:
                from plico_native import app_dir
                directory = app_dir(Path(tmp) / "app/src/main.dx", args.mode == "preview")
                shutil.rmtree(directory, ignore_errors=True)
    name = args.mode + ("-groups" if args.groups else "") + ("-pixi" if args.pixi else "")
    path = args.out or OUT / f"native-{name}.json"
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(json.dumps(samples, indent=2))
    print(name, path)
    for case in dict.fromkeys(s["case"] for s in samples):
        group = [s for s in samples if s["case"] == case]
        times = sorted(s["ms"] for s in group)
        p95 = times[math.ceil(len(times)*.95)-1]
        print(f"{case:10} p50 {median(times):8.2f} ms p95 {p95:8.2f} ms n={len(times)}",
              group[-1].get("units", ""))


if __name__ == "__main__":
    main()
