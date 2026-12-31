"""Verify the pinned native and WebAssembly workers on the Linux Pixi host."""
import json
import os
from pathlib import Path
import struct
import subprocess
import tempfile


def output(*args):
    return subprocess.check_output(args, text=True).strip()


lib = Path(output("llvm-config", "--libdir"))
if lib.resolve() != (Path(os.environ["CONDA_PREFIX"]) / "lib").resolve():
    raise SystemExit(f"llvm-config is outside the active Pixi environment: {lib}")

# Ask the same LLVM installation which component archives it actually uses.
archives = output("llvm-config", "--link-static", "--libnames", "x86codegen",
                  "irreader", "webassemblycodegen").split()
archives += ["liblldCommon.a", "liblldWasm.a"]
for name in archives:
    with (lib / name).open("rb") as archive:
        if archive.read(8) != b"!<arch>\n":
            raise SystemExit(f"Expected a static archive at {archive.name}")
print("LLVM", output("llvm-config", "--version"), lib, len(archives), "archives")

# Read Cargo's build-script report, so old artifacts cannot hide a fallback.
messages = output("cargo", "build", "--locked", "--bin", "deox", "--message-format=json")
workers = {}
for message in map(json.loads, messages.splitlines()):
    if message["reason"] == "build-script-executed":
        workers.update(message["env"])
for key in ("DEOX_DEBUG_WORKER", "DEOX_WASM_WORKER"):
    if key not in workers:
        raise SystemExit(f"Missing {key}. Inspect the build warnings and toolchain overrides.")
    worker = Path(workers[key])
    deps = output("llvm-readobj", "--needed-libs", worker).split("NeededLibraries [", 1)[1]
    if "libllvm" in deps.lower() or "liblld" in deps.lower():
        raise SystemExit(f"{worker} depends on shared LLVM or LLD libraries: {deps}")
    print(worker.name, f"{worker.stat().st_size / 2**20:.1f} MiB", "static LLVM")

# A successful static link alone does not prove the worker can emit an object.
with tempfile.TemporaryDirectory() as tmp:
    batch = Path(tmp) / "probe"
    ir = b"define i32 @probe() { ret i32 42 }\n"
    batch.write_bytes(struct.pack("=Q", len(ir)) + ir + b"\0")
    data = subprocess.check_output([workers["DEOX_DEBUG_WORKER"], batch])
    if data[8:12] != b"\x7fELF" or struct.unpack("=Q", data[:8])[0] != len(data) - 8:
        raise SystemExit("Native LLVM worker did not emit a valid ELF record")
    print("Native LLVM codegen probe passed")
