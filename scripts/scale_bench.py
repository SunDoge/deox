"""Compare equivalent modular programs. Verify each binary outside the timer."""

import argparse
import hashlib
import json
import os
import platform
import re
import shutil
import subprocess as sp
from dataclasses import asdict, dataclass, replace
from functools import lru_cache
from pathlib import Path
from statistics import median
from tempfile import TemporaryDirectory
from time import perf_counter_ns

import graphics_scale as graphics

PAGE = 100
REPEATS = 3000
FIXED_SEED = 31657


@dataclass(frozen=True)
class Case:
    workload: str
    total: int
    live: int
    shape: graphics.Shape | None = None

    def edit(self, root, rust, delta):
        ext = "rs" if rust else "dx"
        if self.shape:
            text = graphics.module(next(graphics.pages(self.shape)), rust, delta)
            name = "batch_0"
        else:
            text = page(0, delta)
            name = "page_0"
        (root / f"{name}.{ext}").write_text(text)

    def reference(self, seed, delta):
        if self.shape:
            return graphics.reference(seed, self.shape, delta)
        for i in range(self.live):
            seed = (seed * 3 + (i if i else delta)) % 65521
            if seed < 97:
                seed += 1
        return seed


def page(start, delta=0):
    # Exactly the same page source is valid Deox and Rust.
    functions, calls = [], []
    for i in range(start, start + PAGE):
        value = i + delta if i == 0 else i
        functions.append(f"""fn apply_{i}(n:i32)->i32 {{
    let x=n*3+{value};
    let y=x%65521;
    if y<97 {{return y+1;}}
    y
}}
""")
        calls.append(f"    n=apply_{i}(n);\n")
    return (
        "".join(functions)
        + "pub fn run(input:i32)->i32 {\n    let mut n=input;\n"
        + "".join(calls)
        + "    n\n}\n"
    )


def chain(root, case, rust):
    ext = "rs" if rust else "dx"
    imports, calls, lines = [], [], 0
    for start in range(0, case.total, PAGE):
        name = f"page_{start}"
        text = page(start)
        (root / f"{name}.{ext}").write_text(text)
        lines += text.count("\n")
        imports.append(f"mod {name};" if rust else f"import app::{name};")
        if start < case.live:
            calls.append(f"    n={name}::run(n);")
    return lines, imports, calls


def project(root, case, rust, repeat=False):
    ext = "rs" if rust else "dx"
    if case.shape:
        lines, imports, calls = graphics.project(root, case.shape, rust)
    else:
        lines, imports, calls = chain(root, case, rust)
    if rust:
        pre = [
            'unsafe extern "C" {fn getpid()->i32;}',
            "fn main() {",
            "    let seed=unsafe {getpid()}%65521;",
        ]
        end = ['    println!("{} {}",seed,n);', "}"]
    else:
        pre = [
            "import std::io;",
            'extern "C" fn getpid()->i32;',
            "fn main()->i32 {",
            "    let seed=getpid()%65521;",
        ]
        end = ['    io::println("{} {}",seed,n);', "    0", "}"]
    if repeat:
        pre[-1] = f"    let seed={FIXED_SEED};"
        calls = [f"    for _step in 0..{REPEATS} {{", *calls, "    }"]
    main = "\n".join([*imports, *pre, "    let mut n=seed;", *calls, *end, ""])
    (root / f"main.{ext}").write_text(main)
    return lines + main.count("\n")


def build(cmd, root, case, delta, *, cache_home=None, repeat=False):
    binary = root / "app"
    binary.unlink(missing_ok=True)
    env = dict(os.environ, XDG_CACHE_HOME=str(cache_home)) if cache_home else None
    start = perf_counter_ns()
    built = sp.run(cmd, cwd=root, env=env, capture_output=True, text=True, check=False)
    ms = (perf_counter_ns() - start) / 1e6
    if built.returncode:
        raise SystemExit(built.stderr)
    # A runtime seed prevents constant folding.
    seed, value = map(int, sp.check_output([binary], cwd=root, text=True).split())
    expected = case.reference(seed, delta)
    if value != expected:
        raise SystemExit(f"wrong result for {case} at seed {seed}: {value} != {expected}")
    stages = {
        k: float(v) for k, v in re.findall(r"^([^:\n]+): ([\d.]+) ms$", built.stderr, re.MULTILINE)
    }
    units = re.search(r"(?:debug|optimized) units: (\d+) reused, (\d+) compiled", built.stderr)
    if repeat and cache_home and "source + object cache hit" not in built.stderr:
        raise SystemExit(f"missing repeat cache hit: {built.stderr}")
    if delta == 0 and not repeat and ("object cache hit" in built.stderr or (units and int(units[1]))):
        raise SystemExit(f"unexpected warm cache: {built.stderr}")
    return {
        "ms": ms,
        "stages": stages,
        "units": list(map(int, units.groups())) if units else None,
        "binary_bytes": binary.stat().st_size,
    }


def command(args, rust):
    if rust:
        # Deox i32 add/multiply wrap, including in Debug.
        return [
            args.rustc,
            "--edition=2024",
            "-Adead_code",
            "-Coverflow-checks=off",
            "-Cdebuginfo=0",
            "-Copt-level=2" if args.release else "-Copt-level=0",
            "main.rs",
            "-o",
            "app",
        ]
    return [args.deox, "build", "main.dx", "--timings", "-o", "app", "-O2" if args.release else "-O0"]


def cached_command(args, rust, cache):
    cmd = command(args, rust)
    if rust:
        cmd.append(f"-Cincremental={cache}")
    elif args.release or args.object_cache or args.function_cache:
        cmd.extend(["--cache-dir", cache])
        if args.function_cache:
            cmd.append("--function-cache")
    return cmd


def cache_size(args, case):
    # One persistent cache per compiler. Count hard-linked files once and
    # keep the application binary and the generated sources outside it.
    results = {}
    for lang in (["deox", "rust"] if args.rust else ["deox"]):
        rust = lang == "rust"
        with TemporaryDirectory(prefix="deox-size-") as tmp:
            root = Path(tmp)
            project(root, case, rust)
            cache = root / "cache"
            cache.mkdir()
            cmd = cached_command(args, rust, cache)
            rows = results[lang] = []
            for i in range(args.cache_edits + 1):
                if i:
                    case.edit(root, rust, i)
                result = build(cmd, root, case, i, cache_home=None if rust else cache)
                files = {}
                for path in cache.rglob("*"):
                    if path.is_file():
                        info = path.stat()
                        files[info.st_dev, info.st_ino] = info.st_size
                rows.append(dict(edits=i, cache_bytes=sum(files.values()), files=len(files), **result))
            first, last = rows[0], rows[-1]
            print(
                f"{case.workload:<12} {lang:<5} {first['cache_bytes'] / 2**20:>10.3f} "
                f"{last['cache_bytes'] / 2**20:>10.3f} {last['files']:>6} "
                f"{last['binary_bytes'] / 2**20:>10.3f}",
                flush=True,
            )
    return dict(**asdict(case), results=results)


def trial(args, root, case, iteration, rust):
    with TemporaryDirectory(dir=root) as cache:
        case.edit(root, rust, 0)
        base = command(args, rust)
        if not rust:
            base.append("--no-cache")
        # Isolate automatic snapshots per trial. The cold invocation must
        # neither read an earlier snapshot nor prime the timed first build.
        result = {"cold": build(base, root, case, 0)}
        if not (args.release or args.cold_only):
            cmd = cached_command(args, rust, cache)
            home = None if rust else cache
            result["first_cached"] = build(cmd, root, case, 0, cache_home=home)
            result["repeat"] = build(cmd, root, case, 0, cache_home=home, repeat=True)
            case.edit(root, rust, iteration + 1)
            result["edit"] = build(cmd, root, case, iteration + 1, cache_home=home)
        return result


def sample(args, case):
    with TemporaryDirectory(prefix="deox-scale-") as tmp:
        root = Path(tmp)
        langs = ["deox", "rust"] if args.rust else ["deox"]
        dirs = {name: root / name for name in langs}
        lines = {}
        results = {name: [] for name in langs}
        for name, directory in dirs.items():
            directory.mkdir()
            lines[name] = project(directory, case, name == "rust")
        for i in range(args.rounds + 1):
            for name in reversed(langs) if i % 2 else langs:
                row = trial(args, dirs[name], case, i, name == "rust")
                if i:  # Warm OS file caches, always use a fresh compiler cache.
                    results[name].append(row)
        for name, rows in results.items():
            times = " ".join(f"{median(r[c]['ms'] for r in rows):>10.2f}" for c in rows[0])
            units = rows[0].get("edit", {}).get("units")
            print(
                f"{case.workload:<12} {name:<5} {lines[name]:>7} {case.total:>7} "
                f"{case.live:>7} {times}  {units or ''}",
                flush=True,
            )
        return dict(lines=lines, **asdict(case), results=results)


def runtime(args, case):
    # Use the same input stream for every binary. Memoize the independent
    # oracle since a fixed-size checksum eventually revisits earlier states.
    step = lru_cache(maxsize=None)(case.reference)
    expected = FIXED_SEED
    for _ in range(REPEATS):
        expected = step(expected, 0)
    with TemporaryDirectory(prefix="deox-run-") as tmp:
        labels = ["single", "auto"] + (["rust"] if args.rust else [])
        results = {}
        for label in labels:
            root = Path(tmp) / label
            root.mkdir()
            rust = label == "rust"
            project(root, case, rust, repeat=True)
            cmd = command(args, rust)
            if label == "single":
                cmd.append("--codegen-units=1")
            built = sp.run(cmd, cwd=root, capture_output=True, text=True, check=False)
            if built.returncode:
                raise SystemExit(built.stderr)
            results[label] = {"binary_bytes": (root / "app").stat().st_size, "ms": []}
        for i in range(args.rounds + 1):
            for label in reversed(labels) if i % 2 else labels:
                binary = Path(tmp) / label / "app"
                start = perf_counter_ns()
                result = sp.check_output([binary])
                ms = (perf_counter_ns() - start) / 1e6
                if result.split() != [str(FIXED_SEED).encode(), str(expected).encode()]:
                    raise SystemExit(f"incorrect {label} loop output: {result!r}")
                if i:
                    results[label]["ms"].append(ms)
        for label, row in results.items():
            print(
                f"{case.workload:<12} {label:<7} {row['binary_bytes']:>10} {median(row['ms']):>12.2f}",
                flush=True,
            )
        return dict(
            **asdict(case), repeats=REPEATS, seed=FIXED_SEED, expected=expected, results=results
        )


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--deox", type=Path, default=Path(os.getenv("DEOX", "target/release/deox")))
    p.add_argument("--rust", action="store_true", help="compare with the active rustup toolchain")
    p.add_argument("--rounds", type=int, default=5)
    suites = p.add_mutually_exclusive_group()
    suites.add_argument(
        "--sizes",
        type=int,
        nargs="+",
        default=[100, 1000, 4000, 5000, 10000, 15000],
        help="chain workload sizes, in arithmetic helpers",
    )
    suites.add_argument(
        "--graphics",
        nargs="*",
        choices=[*graphics.SIZES, "small"],
        help="graphics workloads, default linux and all, in function definitions",
    )
    p.add_argument(
        "--dense",
        action="store_true",
        help="factor graphics operations into shared functions to raise call density",
    )
    p.add_argument("--release", action="store_true", help="use -O2 (cold builds for timings)")
    p.add_argument("--cold-only", action="store_true", help="skip incremental runs")
    p.add_argument(
        "--cache-edits", type=int, metavar="N", help="measure cache bytes across N edits"
    )
    caches = p.add_mutually_exclusive_group()
    caches.add_argument("--object-cache", action="store_true", help="use explicit object caching")
    caches.add_argument("--function-cache", action="store_true", help="force per-function caching")
    p.add_argument("--out", type=Path, default=Path("target/scale-bench.json"))
    p.add_argument(
        "--runtime",
        action="store_true",
        help="compare execution of single-module and automatic -O2 builds over 3000 loops",
    )
    args = p.parse_args()
    if args.cache_edits is not None and (args.cache_edits < 1 or args.runtime or args.cold_only):
        p.error("--cache-edits needs a positive count and cannot use --runtime or --cold-only")
    if (args.object_cache or args.function_cache) and (args.release or args.runtime or args.cold_only):
        p.error("explicit cache modes require a Debug incremental benchmark")
    if args.runtime:
        args.release = True
    args.deox = args.deox.resolve()
    if not args.deox.is_file():
        p.error(f"no compiler at {args.deox}, pass --deox or run pixi run scale-bench")
    if args.dense and (args.graphics is None or "small" in args.graphics):
        p.error("--dense requires --graphics with linux or all")
    if args.rounds < 1 or any(n < PAGE or n % PAGE for n in args.sizes):
        p.error("positive rounds and sizes that are positive multiples of 100 required")
    if args.cold_only or (args.release and not args.cache_edits):
        cache_mode = "off"
    elif args.release or args.object_cache:
        cache_mode = "object"
    else:
        cache_mode = "function" if args.function_cache else "auto"
    report = {
        "machine": platform.platform(),
        "cpus": len(os.sched_getaffinity(0)),
        "compiler": sp.check_output([args.deox, "--version"], text=True).strip(),
        "release": args.release,
        "runtime": args.runtime,
        "cache": cache_mode,
        "rounds": args.rounds,
        "cases": [],
    }
    with args.deox.open("rb") as binary:
        report["compiler_sha256"] = hashlib.file_digest(binary, "sha256").hexdigest()
    if args.rust:
        if shutil.which("rustup"):
            args.rustc = sp.check_output(["rustup", "which", "rustc"], text=True).strip()
        else:
            args.rustc = shutil.which("rustc")
        if not args.rustc:
            p.error("--rust requires a Rust compiler")
        report["rustc"] = sp.check_output([args.rustc, "-vV"], text=True)
    if args.cache_edits:
        report.pop("rounds")
        report.update(cache_edits=args.cache_edits, object_cache=args.object_cache or args.release)
        print("workload     lang   first MiB  final MiB  files    app MiB")
    elif args.runtime:
        print("workload     build        bytes   runtime ms")
    else:
        print(
            "workload     lang    lines   total    live    cold ms"
            + ("" if args.release or args.cold_only else "   first ms  repeat ms    edit ms  [reused, compiled]")
        )
    args.out.parent.mkdir(parents=True, exist_ok=True)
    if args.graphics is not None:
        cases = []
        for name in args.graphics or graphics.SIZES:
            shape = graphics.SIZES.get(name, graphics.SMALL)
            if args.dense:
                shape = replace(shape, dense=True)
                name += "-dense"
            cases.append(Case(name, shape.functions, shape.functions, shape))
    else:
        cases = [
            Case("chain", n, live) for n in args.sizes for live in ([n, PAGE] if n > PAGE else [n])
        ]
    measure = cache_size if args.cache_edits else runtime if args.runtime else sample
    for case in cases:
        report["cases"].append(measure(args, case))
        args.out.write_text(json.dumps(report, indent=2) + "\n")


if __name__ == "__main__":
    main()
