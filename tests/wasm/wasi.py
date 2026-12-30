import sys

import wasmtime

engine = wasmtime.Engine()
linker = wasmtime.Linker(engine)
linker.define_wasi()
for path in sys.argv[1:]:
    store = wasmtime.Store(engine)
    store.set_wasi(wasmtime.WasiConfig())
    module = wasmtime.Module.from_file(engine, path)
    exports = linker.instantiate(store, module).exports(store)
    assert isinstance(exports["memory"], wasmtime.Memory)
    try:
        exports["_start"](store)
    except wasmtime.ExitTrap as err:
        assert err.code == 42, (path, err.code)
        print(path, "returned 42")
    else:
        raise AssertionError(f"{path} returned without proc_exit")
