#!/usr/bin/env bash
# Call real C libraries from ordinary generated packages. Run directly under Pixi.
set -euo pipefail
work=$(mktemp -d "$PWD/target/cffi-check.XXXXXX")
trap 'rm -rf "$work"' EXIT
dx=target/debug/deox
gen=target/debug/deox-bindgen
src=$work/app/src
mkdir -p "$src"
cp examples/cffi/{clock,sort,sqlite,zstd}.dx "$src/"
cat > "$work/app/deox.toml" <<'TOML'
[dependencies]
clock = { path = "../clock" }
libc = { path = "../libc" }
sqlite = { path = "../sqlite" }
zstd = { path = "../zstd" }
TOML

generate() {
    "$gen" --header "$@"
    "$gen" --header "$@" --check
}
generate time.h --function clock_gettime --record timespec --constant CLOCK_MONOTONIC -o "$work/clock"
generate stdlib.h --function qsort,bsearch -o "$work/libc"
generate sqlite3.h -I "$CONDA_PREFIX/include" -o "$work/sqlite" \
    --function sqlite3_open,sqlite3_close,sqlite3_prepare_v2,sqlite3_step,sqlite3_finalize,sqlite3_column_int \
    --nullable-arg sqlite3_prepare_v2:5 --constant SQLITE_OK,SQLITE_ROW
generate zstd.h -I "$CONDA_PREFIX/include" -o "$work/zstd" \
    --function ZSTD_compress,ZSTD_decompress,ZSTD_compressBound,ZSTD_isError --constant ZSTD_CLEVEL_DEFAULT

client() {
    local name=$1
    shift
    local input="$src/$name.dx" exe="$work/$name-client"
    "$dx" check "$input" --all --strict --borrow
    "$dx" build "$input" --emit=llvm-ir | opt -passes=verify -disable-output
    for opt in -O0 --function-cache --sanitize=all -O2; do
        "$dx" build "$input" "$opt" --cache-dir "$work/cache" -o "$exe" "$@"
        LD_LIBRARY_PATH="$CONDA_PREFIX/lib" "$exe"
    done
}
client clock
client sort
client sqlite -L "$CONDA_PREFIX/lib" -lsqlite3
client zstd -L "$CONDA_PREFIX/lib" -lzstd

# A manifest-only ABI change must not be bypassed by the warm object cache.
sed -i 's/x86_64-unknown-linux-gnu/wasm32-wasip1/' "$work/clock/deox.toml"
if "$dx" build "$src/clock.dx" -O0 --cache-dir "$work/cache" -o "$work/clock-client" 2>"$work/error"; then
    exit 1
fi
grep -q 'package ABI targets wasm32-wasip1' "$work/error"
echo 'C header, layout, target, nullability and native library checks passed'
