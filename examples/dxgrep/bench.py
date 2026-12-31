"""Run the dxgrep developer loop with an isolated compiler cache on Linux."""

import argparse
import json
import os
import shutil
import subprocess
import tempfile
from pathlib import Path
from statistics import median
from time import perf_counter_ns


def measure(driver, path, source):
    cache = path / "cache"
    env = dict(os.environ, XDG_CACHE_HOME=str(cache))
    main = path / "main.dx"
    app = path / "dxgrep"
    sample = path / "test.txt"
    sample.write_text("ab42\nAB42\n")
    data = {}
    for step in ("cold", "unchanged", "edit", "release"):
        if step == "cold":
            main.write_text(source)
        if step == "edit":
            old = "Flags(false, false, false, false)"
            assert source.count(old) == 1
            main.write_text(source.replace(old, "Flags(true, false, false, false)"))
        flags = ["-Oz", "--no-cache"] if step == "release" else []
        args = [driver, "build", main, *flags, "-o", app]
        start = perf_counter_ns()
        subprocess.run(args, env=env, check=True)
        data[step + "_ms"] = round((perf_counter_ns() - start) / 1e6, 2)
        if step == "release":
            subprocess.run(["strip", app], check=True)
            data["release_stripped_bytes"] = app.stat().st_size
        else:
            data["debug_bytes"] = app.stat().st_size
        out = subprocess.check_output([app, "--json", "ab42", sample], timeout=5)
        lines = [json.loads(line)["line"] for line in out.splitlines()]
        assert lines == ([1, 2] if step in ("edit", "release") else [1]), lines
    data["cache_bytes"] = sum(p.stat().st_size for p in cache.rglob("*") if p.is_file())
    shutil.rmtree(cache)
    app.unlink()
    return data


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("driver", type=Path)
    cli.add_argument("--rounds", type=int, default=5)
    args = cli.parse_args()
    cpus = sorted(os.sched_getaffinity(0))[:4]
    if len(cpus) != 4 or args.rounds < 1:
        cli.error("requires four CPUs and at least one round")
    os.sched_setaffinity(0, cpus)
    source = Path(__file__).with_name("main.dx").read_text()
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp)
        (root / "deox.toml").touch()
        samples = [measure(args.driver.absolute(), root, source) for _ in range(args.rounds + 1)][1:]
    print(json.dumps({
        "cpus": cpus,
        "medians": {key: median(row[key] for row in samples) for key in samples[0]},
        "samples": samples,
    }, indent=2))
