import sys
from pathlib import Path

import wasmtime

engine = wasmtime.Engine()
linker = wasmtime.Linker(engine)
linker.define_wasi()
for path in sys.argv[1:]:
    store = wasmtime.Store(engine)
    config = wasmtime.WasiConfig()
    if Path(path).name == "output.wasm":
        config.stdout_file = path + ".out"
        config.stderr_file = path + ".err"
    store.set_wasi(config)
    module = wasmtime.Module.from_file(engine, path)
    exports = linker.instantiate(store, module).exports(store)
    assert isinstance(exports["memory"], wasmtime.Memory)
    try:
        exports["_start"](store)
    except wasmtime.ExitTrap as err:
        assert err.code == 42, (path, err.code)
        if Path(path).name == "output.wasm":
            assert Path(path + ".out").read_text() == "FPS: 59.88 中文\n"
            assert Path(path + ".err").read_text() == "[INFO] ticks 42\n"
        print(path, "returned 42")
    else:
        raise AssertionError(f"{path} returned without proc_exit")
