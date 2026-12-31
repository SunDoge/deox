"""Measure packaged Deox debug builds, including link and on-disk cache."""

import argparse
import json
import os
import platform
import re
import shutil
import tempfile
from pathlib import Path
from statistics import median

import bench


def sample(driver, root, workload):
    cache = root / "cache"
    app = root / "app"
    src = root / "src"
    env = dict(os.environ, XDG_CACHE_HOME=str(cache))
    app.unlink(missing_ok=True)
    outputs = []
    row = {}
    for step in ("cold", "unchanged", "edit", "revert"):
        if step != "unchanged":
            if workload == "all":
                bench.source(src, False, step == "edit")
            else:
                text = (bench.ROOT / "examples/json_stream.dx").read_text()
                if step == "edit":
                    text = text.replace("{} {}", "ID {} {}")
                (src / "main.dx").write_text(text)
        ms, _, log = bench.timed(
            [driver, "build", src / "main.dx", "--timings", "-o", app], bench.ROOT, env
        )
        row[step + "_ms"] = round(ms, 2)
        if step == "edit":
            for key in ("IR bytes", "IR groups skipped"):
                match = re.search(rf"^{key}: (\d+)", log, re.MULTILINE)
                row[key.replace(" ", "_")] = int(match[1]) if match else 0
        if step == "unchanged":
            row["link_hits"] = int("executable cache hit" in log)
        _, output, _ = bench.timed([app], bench.ROOT, env, bytes([9, 8, 2]))
        outputs.append(output)
    if outputs[0] != outputs[1] or outputs[0] != outputs[3] or outputs[0] == outputs[2]:
        raise RuntimeError("unexpected output after edit/revert")
    row["cache_bytes"] = sum(p.stat().st_size for p in cache.rglob("*") if p.is_file())
    shutil.rmtree(cache)
    return row, outputs


def main():
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("--before", type=Path, required=True)
    cli.add_argument("--deox", type=Path, required=True)
    cli.add_argument("--rounds", type=int, default=5)
    cli.add_argument("--out", type=Path)
    args = cli.parse_args()
    cpus = sorted(os.sched_getaffinity(0))[:4]
    if len(cpus) != 4 or args.rounds < 1:
        cli.error("requires four available CPUs and at least one round")
    os.sched_setaffinity(0, cpus)
    drivers = {"before": args.before.absolute(), "after": args.deox.absolute()}
    result = {"cpus": cpus, "platform": platform.platform()}
    target = bench.ROOT / "target"
    target.mkdir(exist_ok=True)
    for workload in ("all", "stream"):
        rows = {key: [] for key in drivers}
        with tempfile.TemporaryDirectory(dir=target) as tmp:
            root = Path(tmp)
            src = root / "src"
            if workload == "all":
                bench.prepare(src, False, "all")
            else:
                src.mkdir()
                (src / "deox.toml").touch()
            for i in range(args.rounds + 1):
                oracle = None
                for key in reversed(drivers) if i % 2 else drivers:
                    row, outputs = sample(drivers[key], root, workload)
                    if oracle is not None and outputs != oracle:
                        raise RuntimeError("driver outputs disagree")
                    oracle = outputs
                    if i:
                        rows[key].append(row)
        result[workload] = rows
        for key, data in rows.items():
            print(
                workload,
                key,
                {k: median(r[k] for r in data) for k in data[0]},
                flush=True,
            )
    if args.out:
        args.out.write_text(json.dumps(result, indent=2) + "\n")


if __name__ == "__main__":
    main()
