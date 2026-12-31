# Deox for x86-64 Linux

Keep `bin` and `libexec` together. Add `bin` to PATH or use it directly.
Native linking requires Clang and a system C development environment.

```sh
bin/deox --version
bin/deox check examples/hello.dx --borrow --strict
bin/deox test examples/hello.dx
bin/deox build examples/hello.dx -o hello
./hello
```

The native program should print `Hello, Deox! 42`. Pass `--timings` to inspect
the build. Native `-O2` executables use parallel Clang jobs for large inputs.
Use `--codegen-units 1` with `-O2` to keep all functions in one module.
See `VERSION` and `CHANGELOG.md` for this preview's version and scope.

## Debug build cache

Native Debug builds cache project snapshots automatically at `-O0`. A project
has a `deox.toml` or loads another local module. Debug tests also cache
standalone files. Small programs reuse individual functions. Larger programs
reuse groups. Use `--timings` to see the cache directory and reuse counts.
Release and standalone file builds leave automatic caching off.

Use `--no-cache` to skip compiler cache reads and writes for one invocation.
`deox clean [path]` removes automatic snapshots for the current or specified
project. It preserves build outputs, downloaded Git packages, shared C header
translations and explicit `--cache-dir` directories. Keep the user cache
directory and any custom cache directories private to trusted users.

`bin/deox-bindgen libdesk.so -o desk` generates a Deox package from a Rust
SDK built with `deox-ffi`. Add `--check` to verify a package without rewriting
files. Building the Rust SDK itself requires Cargo and the Deox Rust crates.

## Git packages

In a project with a `deox.toml`, use `deox add ui --git "$REPO" --subdir packages/ui`
and write `import ui;`. Omit `--subdir` for a repository root, or supply a
package directory for a sparse checkout. Use one of `--tag`, `--branch` or
`--rev` (full commit ID) to select a revision. Commit `deox.lock` alongside
the manifest. `deox update ui` refreshes that Git source. Initial fetches and
updates require Git. Run `deox fetch --locked` to populate the shared cache
before `deox build --locked --offline src/main.dx`.

## C declarations

Under `[dependencies]`, set `clock = { header = "time.h" }` to use
`import clock;` and `clock::clock_gettime`. Deox translates the referenced
declarations with Clang and caches the result. Set `pkg-config = ["sqlite3"]`
on a dependency for `sqlite3.h` to obtain compiler and linker flags.

For a standalone source package, use
`bin/deox-bindgen --header time.h --symbol clock_gettime,timespec,CLOCK_MONOTONIC -o clock`.
Generation requires Clang with the target headers. Generated packages record
the target ABI and compile as ordinary Deox source. Link the corresponding
library with `-L /path/to/lib -lsqlite3` or generate with `--pkg-config sqlite3`.

The standard library is embedded. The bundled LLVM worker handles native
-O0 object generation.
Linux needs compatible glibc, libstdc++, libgcc, zlib and zstd.
For optimized native builds and sanitizers use Clang 23. The combination of
`--function-cache` and `--emit obj` uses ld.lld. Cross compilation uses Zig
by default. No Conda or Rust installation is
needed to compile ordinary Deox programs.

## Optional WebAssembly support

This archive excludes the direct Wasm backend and WASI libraries. For
WebAssembly builds install Zig (tested with 0.17.1) or set `DEOX_ZIG` to
its executable. Target checks and JS/TS bindings work without Zig.

```sh
bin/deox build examples/hello.dx --target wasm32-wasi -o hello.wasm
```

For direct LLVM/LLD builds, run `pixi run package-wasm` in the matching
Deox source checkout. Copy `target/components/wasm/<version>` into
`libexec/deox/wasm/<version>` beside this installation. Versions are
unprefixed, as in `VERSION`. External WASI link inputs still require Zig.
No component is downloaded automatically.

Deox is licensed under Apache-2.0. See `LICENSE` for the full terms and
`THIRD_PARTY.txt` for third-party notices.
