"""Integration tests and edit-to-window timing for the real Plico desktop host."""
import ctypes as c
import json
import os
from pathlib import Path
from queue import Queue, Empty
import shutil
from statistics import median
import subprocess as sp
import sys
import tempfile
from threading import Thread
import time

from plico import EXAMPLE, OUT, PACKAGE, dev_env, host, prepare


def fixture(tmp):
    """All edits are made in a private copy, including the Deox dependency."""
    shutil.copytree(EXAMPLE.parents[1], tmp / "app")
    shutil.copytree(PACKAGE, tmp / "plico")
    (tmp / "app/deox.toml").write_text('[dependencies]\nplico = { path = "../plico" }\n')
    return tmp / "app/src/main.dx"


def replace(path, text):
    staging = path.with_suffix(".tmp")
    staging.write_text(text)
    start = time.perf_counter_ns()
    staging.replace(path)
    return start


class Screen:
    """Observe actual Xvfb pixels with one XGetImage round trip per sample."""
    class Image(c.Structure):
        _fields_ = [(s, c.c_int) for s in ("width", "height", "offset", "format")] + [
            ("data", c.c_void_p),
        ] + [(s, c.c_int) for s in ("order", "unit", "bitorder", "pad", "depth", "stride")]

    def __init__(self, window):
        x = self.x = c.CDLL("libX11.so.6")
        x.XOpenDisplay.argtypes = [c.c_char_p]
        x.XOpenDisplay.restype = c.c_void_p
        x.XCloseDisplay.argtypes = [c.c_void_p]
        x.XDefaultRootWindow.argtypes = [c.c_void_p]
        x.XDefaultRootWindow.restype = c.c_ulong
        x.XGetImage.argtypes = [c.c_void_p, c.c_ulong, c.c_int, c.c_int, c.c_uint, c.c_uint,
                                c.c_ulong, c.c_int]
        x.XGetImage.restype = c.POINTER(self.Image)
        x.XDestroyImage.argtypes = [c.POINTER(self.Image)]
        self.display = x.XOpenDisplay(None)
        if not self.display:
            raise RuntimeError("Cannot open the private Xvfb display")

        self.window = window or self.x.XDefaultRootWindow(self.display)

    def title(self):
        # Exclude the pointer, buttons and all animated regions.
        return self.region(22, 22, 380, 40)

    def region(self, x, y, width, height):
        image = self.x.XGetImage(self.display, self.window, x, y, width, height, -1, 2)
        if not image:
            raise RuntimeError("XGetImage failed")
        try:
            return c.string_at(image.contents.data, image.contents.stride * image.contents.height)
        finally:
            self.x.XDestroyImage(image)

    def close(self):
        self.x.XCloseDisplay(self.display)


class Window:
    def __init__(self, program, app, tmp):
        env = dev_env(app, tmp)
        env["DEOX_PLICO_TRACE"] = "1"
        self.module = Path(env["PLICO_WASM_MODULE"])
        self.proc = sp.Popen([program], stdout=sp.PIPE, stderr=sp.STDOUT, env=env)
        self.lines = Queue()

        def collect():
            for line in self.proc.stdout:
                self.lines.put((time.perf_counter_ns(), line.decode(errors="replace").strip()))
            self.lines.put((0, None))

        Thread(target=collect, daemon=True).start()

    def wait(self, prefix):
        messages = []
        try:
            while True:
                now, line = self.lines.get(timeout=8)
                if line is None:
                    break
                if line.startswith(prefix):
                    return now, line[len(prefix):]
                messages.append(line)
        except Empty:
            pass
        raise RuntimeError(f"Expected {prefix} (exit={self.proc.poll()})\n" + "\n".join(messages[-15:]))

    def declared(self, counts, title="Counters"):
        now, labels = self.wait("PLICO_DECLARED ")
        a, b, c = map(str, counts)
        expected = [title, "Local A", a, "Local B", b, "Shared A", c, "Shared B", c]
        assert json.loads(labels) == expected, (labels, expected)
        return now

    def open(self):
        self.declared((0, 0, 0))
        self.id = int(sp.check_output(["xdotool", "search", "--onlyvisible", "--pid",
                                        str(self.proc.pid), "--name", "Deox"]).splitlines()[0])
        self.screen = Screen(self.id)
        # Wait for the first non-blank presentation before testing real input.
        deadline = time.monotonic() + 5
        while len(set(self.screen.title())) < 10:
            if time.monotonic() >= deadline:
                raise RuntimeError("initial Plico frame never reached Xvfb")
            time.sleep(.001)

    def plus(self):
        sp.run(["xdotool", "mousemove", "--window", str(self.id), "99", "209",
                "mousedown", "1", "mouseup", "1"], check=True)

    def close(self):
        if hasattr(self, "screen"):
            self.screen.close()
        self.proc.terminate()
        self.proc.wait(timeout=5)


def check_reload(win, app):
    body = app.read_text()
    win.plus()
    win.declared((1, 0, 0))
    replace(app, body + "\nfn invalid(\n")
    win.wait("Deox build failed:")
    win.plus()
    win.declared((2, 0, 0))
    changed = body.replace('"Counters"', '"Updated"').replace("return value + 1", "return value + 5")
    replace(app, changed)
    win.declared((2, 0, 0), "Updated")
    win.plus()
    win.declared((7, 0, 0), "Updated")

    # A valid Wasm binary can still produce an invalid view. Keep the old
    # program, and use the latest state when a later good build arrives.
    replace(app, changed.replace('buttons.button(id + 2,', 'buttons.button(id,'))
    win.wait("Deox reload rejected:")
    win.plus()
    win.declared((12, 0, 0), "Updated")
    replace(win.module, "broken Wasm")
    win.wait("Deox load failed:")
    win.plus()
    win.declared((17, 0, 0), "Updated")
    # A trap in the new guest's first call must not replace a healthy instance.
    replace(app, changed.replace("let mut state = initial()", "assert(false)\n        let mut state = initial()"))
    win.wait("Deox reload rejected:")
    renamed = changed.replace("local_a", "total_a").replace(
        "total_a: i32", '#[rename("local_a")] total_a: i32')
    replace(app, renamed.replace('"Updated"', '"Migrated"'))
    win.declared((17, 0, 0), "Migrated")
    # A dependency-only edit must wake the same idle desktop window.
    package = app.parents[2] / "plico/src/lib.dx"
    replace(package, package.read_text() + "\n// edited\n")
    win.declared((17, 0, 0), "Migrated")
    assert win.proc.poll() is None
    print("desktop reload: state, clicks, rollback, migration and dependency edit passed")


def bench(win, app):
    body = app.read_text()
    results = []
    count = 0
    step = 1
    for i in range(23):
        title = f"Counter {100 + i}"
        for case in ("label", "logic"):
            if case == "logic":
                step += 1
            before = win.screen.title()
            code = body.replace('"Counters"', f'"{title}"').replace(
                "return value + 1", f"return value + {step}")
            start = replace(app, code)
            _, compile_ms = win.wait("PLICO_BUILT ")
            declared = win.declared((count, 0, 0), title)
            visible_ms = None
            if case == "label":
                deadline = time.monotonic() + 4
                while win.screen.title() == before:
                    if time.monotonic() > deadline:
                        raise RuntimeError("label change did not reach the window")
                    time.sleep(.00025)
                visible_ms = (time.perf_counter_ns() - start) / 1e6
            else:
                # Logic-only changes have no visible output before the next click.
                win.plus()
                count += step
                win.declared((count, 0, 0), title)
            if i >= 2:
                results.append(dict(case=case, compile_ms=float(compile_ms),
                                    declare_ms=(declared - start) / 1e6, visible_ms=visible_ms))
    summarize(results, "timings.json")


def summarize(results, file):
    (OUT / file).write_text(json.dumps(results, indent=2))
    print("21 saves per case after 2 warmups, milliseconds, Xvfb")
    for case in ("label", "logic"):
        for key in ("compile_ms", "declare_ms", "visible_ms"):
            vals = [r[key] for r in results if r["case"] == case and r.get(key) is not None]
            if vals:
                print(f"{case:5s} {key:12s} p50 {median(vals):.2f}  p95 {sorted(vals)[-2]:.2f}")
    print(OUT / file, flush=True)


def desktop(program, mode):
    with tempfile.TemporaryDirectory(dir=OUT) as directory:
        tmp = Path(directory)
        app = fixture(tmp)
        win = Window(program, app, tmp)
        try:
            win.open()
            (bench if mode == "bench" else check_reload)(win, app)
        finally:
            win.close()


def check_capture(dev, native):
    with tempfile.TemporaryDirectory(dir=OUT) as directory:
        env = dev_env(EXAMPLE, Path(directory))
        env["DEOX_PLICO_TRACE"] = "1"
        env["DEOX_PLICO_SCENARIO"] = str(EXAMPLE.parents[1] / "clicks.json")
        for program, image in [(dev, "dev.png"), (native, "native.png")]:
            env["DEOX_PLICO_CAPTURE"] = str(OUT / image)
            out = sp.check_output([program], env=env, text=True)
            labels = [json.loads(s.split(" ", 1)[1]) for s in out.splitlines()
                      if s.startswith("PLICO_DECLARED ")]
            assert [row[2::2] for row in labels] == [
                ["0", "0", "0", "0"], ["1", "0", "0", "0"], ["1", "-1", "0", "0"],
                ["1", "-1", "1", "1"], ["1", "-1", "2", "2"]], out
        dev_png = (OUT / "dev.png").read_bytes()
        assert dev_png.startswith(b"\x89PNG") and (OUT / "native.png").read_bytes() == dev_png
        print("Wasm and native clicks and screenshots match:", OUT / "dev.png")


def check_native(exe):
    # Exercise the actual shipping feature set without any compiler or module.
    env = {k: v for k, v in os.environ.items()
           if not (k.startswith("DEOX") or k.startswith("PLICO_"))}
    proc = sp.Popen([exe], env=env)
    screen = Screen(None)
    try:
        win = sp.check_output(["xdotool", "search", "--sync", "--onlyvisible", "--pid",
                               str(proc.pid), "--name", "Deox"], timeout=8).splitlines()[0]
        def value():
            return screen.region(42, 136, 145, 40)

        def until(ready):
            deadline = time.monotonic() + 5
            while not ready():
                if proc.poll() is not None or time.monotonic() > deadline:
                    raise RuntimeError("native counter did not update")
                time.sleep(.001)
        until(lambda: len(set(value())) > 10)
        zero = value()
        for x, changed in [(99, True), (149, False)]:
            sp.run(["xdotool", "mousemove", "--window", win, str(x), "209", "click", "1"],
                   check=True)
            until(lambda: (value() != zero) == changed)
        print("native desktop: increment and reset passed without preview or Wasm")
    finally:
        screen.close()
        proc.terminate()
        proc.wait(timeout=5)


def rust_bench():
    """Compare the checkout's committed counter without ever editing its sources."""
    checkout = (OUT / "checkout").resolve()
    revision = sp.check_output(["git", "rev-parse", "HEAD"], cwd=checkout, text=True).strip()
    cargo, rustc = (sp.check_output(["rustup", "which", exe], text=True).strip()
                    for exe in ("cargo", "rustc"))
    env = dict(os.environ, RUSTC=rustc, CARGO_INCREMENTAL="1", CARGO_CACHE_RUSTC_INFO="1")
    for name in ("RUSTC_WRAPPER", "RUSTC_WORKSPACE_WRAPPER"):
        env.pop(name, None)
    print(f"Rust counter at Plico {revision} (direct Cargo + incremental rustc)", flush=True)
    with tempfile.TemporaryDirectory(dir=OUT) as directory:
        root = Path(directory)
        with tempfile.TemporaryFile() as archive:
            sp.run(["git", "archive", revision, "Cargo.toml", "Cargo.lock", ".cargo",
                    "examples", "crates", "apps", "LICENSE", "README.md", "tests",
                    "backend", "benchmarks", "tools", "tyle", "scripts"],
                   stdout=archive, cwd=checkout, check=True)
            archive.seek(0)
            sp.run(["tar", "-xf", "-"], stdin=archive, cwd=root, check=True)
        src = root / "examples/counter.rs"
        original = src.read_text()
        assert "Local A · application state" in original and "*count += 1" in original
        cmd = [cargo, "build", "--example", "counter", "--locked", "--offline", "--quiet",
               "--target-dir", root / "target"]
        exe = root / "target/debug/examples/counter"
        start = time.perf_counter_ns()
        sp.run(cmd, cwd=root, env=env, check=True)
        print(f"Rust empty target, one build {(time.perf_counter_ns() - start) / 1e9:.2f} s", flush=True)
        sp.run(["xvfb-run", "-a", "-s", "-screen 0 640x480x24", sys.executable,
                "-B", __file__, "rust-window", root, exe, *cmd], check=True, env=env)


def rust_window(root, exe, *cmd):
    # Keep a root connection open across restarts. On this private X server
    # the only surface is the 640x480 desktop example, at (0,0).
    screen = Screen(None)
    src = Path(root) / "examples/counter.rs"
    original = src.read_text()
    step = 1
    samples = []
    seen = set()
    try:
        for i in range(23):
            label = f"Counter {100 + i}"
            for case in ("label", "logic"):
                if case == "logic":
                    step += 1
                code = original.replace("Local A · application state", label).replace(
                    "*count += 1", f"*count += {step}")
                start = replace(src, code)
                sp.run(cmd, cwd=root, check=True)
                compile_ms = (time.perf_counter_ns() - start) / 1e6
                visible_ms = None
                if case == "label":
                    assert len(set(screen.title())) < 10, "expected a blank Xvfb screen"
                    proc = sp.Popen([exe], cwd=root)
                    try:
                        deadline = time.monotonic() + 8
                        while len(set(pixels := screen.title())) < 10:
                            if proc.poll() is not None or time.monotonic() > deadline:
                                raise RuntimeError("Rust counter did not present a frame")
                            time.sleep(.00025)
                        visible_ms = (time.perf_counter_ns() - start) / 1e6
                        assert pixels not in seen, "Rust window reused a previous label"
                        seen.add(pixels)
                    finally:
                        proc.terminate()
                        proc.wait(timeout=5)
                if i >= 2:
                    samples.append(dict(case=case, compile_ms=compile_ms, visible_ms=visible_ms))
    finally:
        screen.close()
    summarize(samples, "rust-timings.json")


def main(mode):
    for cmd in ("xvfb-run", "xdotool", "xauth"):
        if not shutil.which(cmd):
            sys.exit(f"Install {cmd} for the isolated desktop test")
    prepare()
    for key in ("WAYLAND_DISPLAY", "WAYLAND_SOCKET", "DEOX_PLICO_CAPTURE", "DEOX_PLICO_SCENARIO"):
        os.environ.pop(key, None)
    software = Path("/usr/share/vulkan/icd.d/lvp_icd.json")
    if software.is_file():
        os.environ.setdefault("VK_DRIVER_FILES", str(software))
    if mode == "check":
        dx = os.environ["DEOX"]
        for src in (EXAMPLE, PACKAGE / "src/lib.dx"):
            sp.run([dx, "test", src, "--sanitize", "all"], check=True)
        for profile in ("debug", "release"):
            target = "wasm32-freestanding" if profile == "debug" else "native"
            sp.run([dx, "check", EXAMPLE, "--profile", profile, "--target", target,
                    "--all", "--strict", "--borrow"], check=True)
        host(EXAMPLE, test=True)
    dev = host(EXAMPLE)
    if mode == "check":
        check_capture(dev, host(EXAMPLE, native=True, preview=True))
        native = host(EXAMPLE, native=True)
        sp.run(["xvfb-run", "-a", "-s", "-screen 0 640x480x24", sys.executable, "-B",
                __file__, "native", native], check=True)
    sp.run(["xvfb-run", "-a", sys.executable, "-B", __file__, "desktop", dev, mode], check=True)
    if mode == "bench" and "--rust" in sys.argv:
        rust_bench()


if __name__ == "__main__":
    if sys.argv[1] == "desktop":
        desktop(*sys.argv[2:])
    elif sys.argv[1] == "native":
        check_native(sys.argv[2])
    elif sys.argv[1] == "rust-window":
        rust_window(*sys.argv[2:])
    else:
        main(sys.argv[1])
