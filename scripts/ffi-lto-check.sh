#!/usr/bin/env bash
# Linux x86-64 smoke test for Rust -> Deox -> Rust ThinLTO.
set -euo pipefail
dir=$(mktemp -d "$PWD/target/ffi-lto.XXXXXX")
trap 'rm -rf "$dir"' EXIT
export OUT_DIR="$dir"
dx=target/debug/deox
"$dx" build examples/ffi/math.dx --emit=rust -o "$dir/bindings.rs"
"$dx" build examples/ffi/math.dx --emit=llvm-ir -o "$dir/math.ll"
rustc -vV | grep 'LLVM version'
ld.lld --version
for mode in native thin; do
    cc_flags=()
    rust_flags=()
    if [[ $mode == thin ]]; then
        cc_flags=(-flto=thin)
        rust_flags=(-Clinker-plugin-lto)
    fi
    clang --no-default-config -Wno-override-module -O2 "${cc_flags[@]}" \
        -c "$dir/math.ll" -o "$dir/math.o"
    rustc --edition=2024 -O "${rust_flags[@]}" -Clinker=/usr/bin/cc \
        -Clink-arg=-fuse-ld=lld -Clink-arg="-B$CONDA_PREFIX/bin" \
        -Clink-arg="$dir/math.o" examples/ffi/host.rs -o "$dir/$mode"
    "$dir/$mode"
    llvm-nm --defined-only "$dir/$mode" >"$dir/$mode.symbols"
done

# The control must retain both calls. For this constant test case, ThinLTO
# can fold the full round trip, including the callback into Rust.
for symbol in dx_first dx_update dx_zoom rust_sum; do
    grep -q " $symbol$" "$dir/native.symbols"
    if grep -q " $symbol$" "$dir/thin.symbols"; then
        echo "ThinLTO retained $symbol" >&2
        exit 1
    fi
done
echo "Rust/Deox FFI passed with and without ThinLTO. All four FFI symbols eliminated."
