"""Integration tests and edit-to-window timing for the real Plico desktop host."""
import ctypes as c
import json
import os
import re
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
from plico_native import app_dir, PREVIEW_LIB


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
    def __init__(self, program, env):
        env["DEOX_PLICO_TRACE"] = "1"
        if "PLICO_WASM_MODULE" in env:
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

    def declaration(self):
        _, identities = self.wait("PLICO_IDENTITIES ")
        self.ids = json.loads(identities)
        now, labels = self.wait("PLICO_DECLARED ")
        return now, json.loads(labels)

    def declared(self, counts, title="Counters"):
        now, labels = self.declaration()
        a, b, c = map(str, counts)
        expected = [title, "Local A", a, "Local B", b, "Shared A", c, "Shared B", c]
        assert labels == expected, (labels, expected)
        return now

    def open(self, counts=(0, 0, 0)):
        self.declared(counts)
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
    replace(app, changed.replace('plico::button(action_base + 2,', 'plico::button(action_base,'))
    win.wait("Deox reload rejected:")
    win.plus()
    win.declared((12, 0, 0), "Updated")
    replace(win.module, "broken Wasm")
    win.wait("Deox load failed:")
    win.plus()
    win.declared((17, 0, 0), "Updated")
    # A trap in the new guest's first call must not replace a healthy instance.
    replace(app, changed.replace("let mut state = initial()", "assert(false);\n        let mut state = initial()"))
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
        win = Window(program, dev_env(app, tmp))
        try:
            win.open()
            (bench if mode == "bench" else check_reload)(win, app)
        finally:
            win.close()


def check_site_codegen(dx):
    # Distinct source call sites, not a runtime loop. Keep the actual Plico
    # methods in the test, including the library-defined comptime mapper.
    with tempfile.TemporaryDirectory(dir=OUT) as directory:
        app = fixture(Path(directory))
        buttons = "".join(f'    plico::button({i + 1}, "x").show(&mut ui);\n' for i in range(1000))
        app.write_text("""import plico;
#[export] fn declare(out: &mut [u8]) -> usize {
    let mut ui = plico::Ui::new(out, "");
""" + buttons + "    ui.finish()\n}\n")
        ir = sp.check_output([dx, "build", app, "--emit", "llvm-ir"], text=True)
        assert len(re.findall(r"^define .*@method\.\d+\.show\(", ir, re.M)) == 1
        ids = re.findall(r"call .*@method\.\d+\.show\(.*i64 (\d+)\)", ir)
        assert len(ids) == len(set(ids)) == 1000
        assert "widget_site" not in ir, "site mapper leaked into runtime code"
        assert "$button(" not in ir, "simple button factory was not folded"
        declare = ir.split("@declare(", 1)[1].split("\n}", 1)[0]
        assert declare.count("alloca") == 1, "only the Ui context needs an address"
        print("Plico codegen: 1,000 constant site IDs, one Button.show and one Ui slot")


def check_capture(dev, native):
    with tempfile.TemporaryDirectory(dir=OUT) as directory:
        env = dev_env(EXAMPLE, Path(directory))
        env["DEOX_PLICO_TRACE"] = "1"
        env["DEOX_PLICO_SCENARIO"] = str(EXAMPLE.parents[1] / "clicks.json")
        keys = []
        for program, image in [(dev, "dev.png"), (native, "native.png")]:
            env["DEOX_PLICO_CAPTURE"] = str(OUT / image)
            out = sp.check_output([program], env=env, text=True)
            labels = [json.loads(s.split(" ", 1)[1]) for s in out.splitlines()
                      if s.startswith("PLICO_DECLARED ")]
            mounts = [json.loads(s.split(" ", 1)[1]) for s in out.splitlines()
                      if s.startswith("PLICO_IDENTITIES ")]
            assert len(mounts) == len(labels) and all(row == mounts[0] for row in mounts)
            keys.append([key for key, _ in mounts[0]])
            assert [row[2::2] for row in labels] == [
                ["0", "0", "0", "0"], ["1", "0", "0", "0"], ["1", "-1", "0", "0"],
                ["1", "-1", "1", "1"], ["1", "-1", "2", "2"]], out
        assert keys[0] == keys[1], "Wasm and native widget keys disagree"
        dev_png = (OUT / "dev.png").read_bytes()
        assert dev_png.startswith(b"\x89PNG") and (OUT / "native.png").read_bytes() == dev_png
        print("Wasm and native clicks and screenshots match:", OUT / "dev.png")


def check_preview(exe):
    env = dict(os.environ, DEOX_PLICO_STATE='{"local_a":42,"shared":17}')
    win = Window(exe, env)
    try:
        win.open((42, 0, 17))
        original = win.ids
        assert len(original) == len({key for key, _ in original}) == 31
        win.plus()
        win.declared((43, 0, 17))
        assert win.ids == original, "click remounted a widget"
        print("native preview: injected first frame, click and 31 stable mounts passed")
    finally:
        win.close()


def check_injection():
    # Exercise the public CLI, including its handling of files and stdin.
    with tempfile.TemporaryDirectory(dir=OUT) as directory:
        tmp = Path(directory).resolve()
        env = dict(os.environ, DEOX_PLICO_TRACE="1", DEOX_PLICO_TIMINGS="1")
        png = tmp / "preview.png"
        logs = []

        def capture(*args, app=EXAMPLE, stdin=None, error=None):
            png.unlink(missing_ok=True)
            cmd = [sys.executable, "-B", Path(__file__).with_name("plico.py"),
                   "capture", app, "-o", png, *args]
            result = sp.run(cmd, env=env, capture_output=True, text=True, input=stdin, timeout=60)
            logs.append(result.stderr)
            if error:
                assert result.returncode and error in result.stderr, result.stderr
                assert not png.exists()
                return
            assert result.returncode == 0, result.stderr
            assert png.read_bytes().startswith(b"\x89PNG")
            return [json.loads(line.split(" ", 1)[1])[2::2]
                    for line in result.stdout.splitlines() if line.startswith("PLICO_DECLARED ")]

        source = EXAMPLE.parents[1] / "state.json"
        expected = [["42", "-3", "17", "17"]]
        assert capture("--state", source) == expected
        reference = png.read_bytes()
        assert capture("--state", source.read_text()) == expected and png.read_bytes() == reference
        assert capture("--state", "-", stdin=source.read_text()) == expected and png.read_bytes() == reference
        assert capture("--state", '{"local_b":7}') == [["0", "7", "0", "0"]]
        assert capture() == [["0", "0", "0", "0"]]
        scenario = tmp / "scenario.json"
        recipe = json.loads((EXAMPLE.parents[1] / "clicks.json").read_text())
        recipe["state"] = dict(local_a=42, local_b=-3, shared=3)
        scenario.write_text(json.dumps(recipe))
        assert capture("--scenario", scenario, "--state", '{"shared":17}') == [
            *expected, ["43", "-3", "17", "17"], ["43", "-4", "17", "17"],
            ["43", "-4", "18", "18"], ["43", "-4", "19", "19"]]
        for data, error in [('{"unknown":1}', "unknown state field 'unknown'"),
                            ('{"local_a":2147483648}', "expected i32"),
                            ('{"local_a":false}', "expected i32"),
                            ('[]', "expected a JSON state object"), ('{', "invalid state JSON")]:
            capture("--state", data, error=error)
        print("native capture: file, inline JSON, stdin, defaults, overrides and click replay passed")

        # The default view deliberately fails. Successful capture proves the
        # first call already sees the patch, preserving nonzero omitted fields.
        app = fixture(tmp)
        directory = app_dir(app, True)
        exe = directory / "deox-plico"
        adapter = directory / "entry.o"
        platform = directory / PREVIEW_LIB
        original = app.read_text()
        assert capture("--state", source, app=app) == expected
        rust_files = (adapter.stat().st_mtime_ns, platform.stat().st_mtime_ns)
        edited = original.replace("return value + 1", "return value + 7")
        app.write_text(edited)
        assert capture("--scenario", scenario, "--state", source, app=app)[-1] == [
            "49", "-4", "31", "31"]
        assert all(f"Plico {kind}" in logs[-1] for kind in ("host reused", "adapter reused", "link:")), logs[-1]
        if "worker unavailable" not in logs[-1]:
            assert re.search(r"debug units: [1-9]\d* reused, 1 compiled", logs[-1]), logs[-1]
        assert (adapter.stat().st_mtime_ns, platform.stat().st_mtime_ns) == rust_files
        previous = exe.stat().st_mtime_ns
        # A library with the wrong ABI must fail before replacing a runnable build.
        app.write_text(edited.replace("fn deox_ui(", "fn wrong_entry("))
        capture(app=app, error="deox_ui")
        assert exe.stat().st_mtime_ns == previous
        sp.run([exe], env=dict(env, DEOX_PLICO_CAPTURE=str(png)), check=True, stdout=sp.PIPE)
        assert png.read_bytes().startswith(b"\x89PNG")
        print("native link: one edited function, Rust host and adapter reused, invalid ABI rejected")

        app.write_text(original)
        src = app.read_text().replace("State(0, 0, 0)", "State(4, 9, 5)")
        src = src.replace("local_a: i32, local_b: i32", '#[rename("count")] local_a: i32, #[transient] local_b: i32')
        src = src.replace("    let mut ui =", "    if state.local_a == 4 { return 0; }\n    let mut ui =")
        app.write_text(src)
        data = app.parents[1] / "state.json"
        data.write_text('{"count":8}')
        assert capture("--state", data, app=app) == [["8", "9", "5", "5"]]
        assert "Plico host reused" in logs[-1] and "Plico adapter rustc" in logs[-1], logs[-1]
        assert platform.stat().st_mtime_ns == rust_files[1]
        previous = exe.stat().st_mtime_ns
        data.write_text('{"count":12}')
        assert capture("--state", data, app=app) == [["12", "9", "5", "5"]]
        assert exe.stat().st_mtime_ns == previous, "editing a fixture relinked the host"
        assert "Plico link reused" in logs[-1], logs[-1]
        capture("--state", '{"local_b":1}', app=app, error="unknown state field 'local_b'")
        print("native capture: first view, aliases, transient fields and fixture reuse passed")
        shutil.rmtree(directory)


def check_standalone_host():
    cmd = [sys.executable, "-B", Path(__file__).with_name("plico.py"), "build"]
    env = dict(os.environ, DEOX="/missing/deox", DEOX_APP="/missing/app.dx")
    for flags in (["--preview"], []):
        path = sp.check_output([*cmd, "--host-only", *flags], env=env, text=True)
        assert Path(path.strip().splitlines()[-1]).is_file(), path
    with tempfile.TemporaryDirectory(dir=OUT) as tmp:
        directory = Path(tmp) / "standalone preview"
        sp.run([*cmd, "--preview", EXAMPLE, "--out-dir", directory], check=True)
        assert (directory / PREVIEW_LIB).is_file()
        sp.run(["xvfb-run", "-a", sys.executable, "-B", __file__, "preview",
                directory / "deox-plico-preview"], check=True)
    print("native host: independent Cargo builds and relocated preview passed")


def check_native(exe):
    # Exercise the actual shipping feature set without any compiler or module.
    env = {k: v for k, v in os.environ.items()
           if not (k.startswith("DEOX") or k.startswith("PLICO_"))}
    assert b"DEOX_PLICO_STATE" not in Path(exe).read_bytes()
    assert PREVIEW_LIB.encode() not in Path(exe).read_bytes()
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
    for key in ("WAYLAND_DISPLAY", "WAYLAND_SOCKET", "DEOX_PLICO_CAPTURE", "DEOX_PLICO_SCENARIO", "DEOX_PLICO_STATE"):
        os.environ.pop(key, None)
    software = Path("/usr/share/vulkan/icd.d/lvp_icd.json")
    if software.is_file():
        os.environ.setdefault("VK_DRIVER_FILES", str(software))
    if mode == "check":
        dx = os.environ["DEOX"]
        for src in (EXAMPLE, PACKAGE / "src/lib.dx"):
            sp.run([dx, "test", src, "--sanitize", "all"], check=True)
        configs = [("debug", "native"), ("release", "native")]
        if "--watch" in sys.argv:
            configs.append(("debug", "wasm32-freestanding"))
        for profile, target in configs:
            sp.run([dx, "check", EXAMPLE, "--profile", profile, "--target", target,
                    "--all", "--strict", "--borrow"], check=True)
        check_site_codegen(dx)
        host(EXAMPLE, native=True, preview=True, test=True)
        check_standalone_host()
        check_injection()
        native = host(EXAMPLE, native=True)
        sp.run(["xvfb-run", "-a", "-s", "-screen 0 640x480x24", sys.executable, "-B",
                __file__, "native", native], check=True)
        if "--watch" not in sys.argv:
            return
        host(EXAMPLE, test=True)
    dev = host(EXAMPLE)
    if mode == "check":
        check_capture(dev, host(EXAMPLE, native=True, preview=True))
    sp.run(["xvfb-run", "-a", sys.executable, "-B", __file__, "desktop", dev, mode], check=True)
    if mode == "bench" and "--rust" in sys.argv:
        rust_bench()


if __name__ == "__main__":
    if sys.argv[1] == "desktop":
        desktop(*sys.argv[2:])
    elif sys.argv[1] == "preview":
        check_preview(sys.argv[2])
    elif sys.argv[1] == "native":
        check_native(sys.argv[2])
    elif sys.argv[1] == "rust-window":
        rust_window(*sys.argv[2:])
    else:
        main(sys.argv[1])
