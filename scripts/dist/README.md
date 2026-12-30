# Deox for x86-64 Linux

Keep `bin` and `libexec` together. Add `bin` to PATH or use it directly.

```sh
echo 'fn main() -> i32 { 42 }' > answer.dx
bin/deox check answer.dx
bin/deox build answer.dx -o answer
bin/deox build answer.dx --target wasm32-wasi -o answer.wasm
```

`bin/deox-bindgen libdesk.so -o desk` generates a Deox package from a Rust
SDK built with `deox-ffi`. Add `--check` to verify a package without rewriting
files. Building the Rust SDK itself requires Cargo and the Deox Rust crates.

Use `bin/deox-bindgen --header time.h --function clock_gettime --record timespec --constant CLOCK_MONOTONIC -o clock` to import selected C declarations.
Generation requires Clang with the target headers. Generated packages record
the target ABI and compile as ordinary Deox source. The C library still needs
to be linked, for example with `-L /path/to/lib -lsqlite3`.

The standard library is embedded. The bundled LLVM workers handle native
-O0 object generation and WebAssembly, including the WASI command runtime.
Linux needs compatible glibc, libstdc++, libgcc, zlib and zstd. Native
executable linking still uses Clang and a system C development environment.
For optimized native builds and sanitizers use Clang 23. The combination of `--function-cache` and `--emit obj` uses ld.lld. Other cross targets
and external Wasm link inputs require Zig. No Conda or Rust installation is
needed to compile ordinary Deox programs.
