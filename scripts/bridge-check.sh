#!/usr/bin/env bash
# Linux x86-64. Generate packages from actual Cargo libraries, never from
# the source. Keep Cargo artifacts between runs and isolate generated files.
set -euo pipefail
work=$(mktemp -d "$PWD/target/bridge-check.XXXXXX")
trap 'rm -rf "$work"' EXIT
dx=target/debug/deox
gen=$PWD/target/debug/deox-bindgen
sdk=$PWD/target/bridge-sdk
manifest=examples/bridge/Cargo.toml
src=$work/app/src
mkdir -p "$src"
printf '[dependencies]\ndesk={path="../desk"}\n' > "$work/app/deox.toml"
cp examples/bridge/*.dx "$src"
args=(--locked --manifest-path "$manifest" --target-dir "$sdk")
out=(-o "$work/desk")
run_client() {
    local status=0
    "$dx" build "$src/client.dx" -o "$work/client" "$@"
    "$work/client" || status=$?
    echo "Deox client $* returned $status"
    test "$status" = 42
}

cargo build "${args[@]}" --lib
lib=$sdk/debug/libdesk
"$gen" "$lib.so" "${out[@]}"
"$gen" "$lib.a" "${out[@]}" --namespace desk --check
llvm-strip --strip-all "$lib.so" -o "$work/stripped.so"
"$gen" "$work/stripped.so" "${out[@]}" --check
# A no-op generation must preserve source mtime for incremental builds.
touch -d @1000000000 "$work/desk/src/lib.dx"
"$gen" "$lib.so" "${out[@]}"
test "$(stat -c %Y "$work/desk/src/lib.dx")" = 1000000000
echo 'user notes' > "$work/private.dx"
mkdir -p "$work/private/src"
cp "$work/private.dx" "$work/private/src/lib.dx"
if "$gen" "$lib.a" -o "$work/private" 2>"$work/error"; then exit 1; fi
grep -q 'refusing to overwrite' "$work/error"
cmp "$work/private.dx" "$work/private/src/lib.dx"
test ! -f "$work/private/deox.toml"

"$dx" check "$src/client.dx" --all --strict --borrow
"$dx" build "$src/client.dx" --emit=llvm-ir | opt -passes=verify -disable-output
run_client --link "$lib.a" --function-cache --cache-dir "$work/cache"
run_client --link "$lib.so" --function-cache --cache-dir "$work/cache"
run_client --link "$lib.a" --sanitize all
cargo build "${args[@]}" --release --lib
"$gen" "$sdk/release/libdesk.a" "${out[@]}" --check
"$gen" "$sdk/release/libdesk.so" "${out[@]}" --check
run_client --link "$sdk/release/libdesk.a" -O2

# Check an unindexed archive and a single relocatable object. A stale type
# guard must fail even though the exported function signatures still match.
(
    cd "$work"
    mapfile -t members < <(llvm-ar t "$sdk/release/libdesk.a" | grep '^desk[.-].*\.o$')
    test "${#members[@]}" -gt 0
    llvm-ar x "$sdk/release/libdesk.a" "${members[@]}"
    llvm-ar rcS unindexed.a "${members[@]}"
    "$gen" unindexed.a -o desk --check
    ld.lld -r "${members[@]}" -o desk.o
    "$gen" desk.o -o desk --check
    guard=$(llvm-nm --defined-only desk.o | awk '/ dx_v1_desk_type_Point_[a-f0-9]+_guard$/ {print $3}')
    test -n "$guard"
    llvm-objcopy --redefine-sym "$guard=obsolete_layout" desk.o missing.o
    if "$gen" missing.o -o desk --check 2>error; then exit 1; fi
    grep -q "missing C symbol $guard" error
)

# Rust -> Deox -> generated Rust adapter. Prove both calls and the enum
# layout guard disappear in this particular ThinLTO build.
export DEOX_BINDINGS="$work/lto.rs"
"$dx" build "$src/lto.dx" --emit=rust -o "$DEOX_BINDINGS"
"$dx" build "$src/lto.dx" --emit=llvm-ir -o "$work/lto.ll"
target=x86_64-unknown-linux-gnu
for mode in native thin; do
    cc=()
    flags="-Clinker=/usr/bin/cc -Clink-arg=-fuse-ld=lld -Clink-arg=-B$CONDA_PREFIX/bin"
    if [[ $mode == thin ]]; then
        cc=(-flto=thin)
        flags+=" -Clinker-plugin-lto"
    fi
    clang --no-default-config -Wno-override-module -O2 "${cc[@]}" -c "$work/lto.ll" -o "$work/$mode.o"
    RUSTFLAGS="$flags" cargo rustc "${args[@]}" --features lto-host --release --target "$target" \
        --bin lto -- -Clink-arg="$work/$mode.o"
    exe=$sdk/$target/release/lto
    "$exe"
    llvm-nm --defined-only "$exe" > "$work/$mode.symbols"
    if grep -Eq ' dx_v.*_meta$' "$work/$mode.symbols"; then
        echo "SDK metadata was retained in the executable" >&2
        exit 1
    fi
done
for symbol in 'answer' 'dx_v1_desk__is_empty_[a-f0-9]+' 'dx_v1_desk_type_InputError_[a-f0-9]+_guard'; do
    grep -Eq " $symbol$" "$work/native.symbols"
    if grep -Eq " $symbol$" "$work/thin.symbols"; then
        echo "ThinLTO retained $symbol" >&2
        exit 1
    fi
done
echo "ThinLTO eliminated the Deox entry, Rust adapter and type guard."

# A single Rust runtime drives both sides. Include the async SDK as an
# rlib in the host, never a second copy of the task registry in a cdylib.
cargo build "${args[@]}" --lib --features async
if "$gen" "$lib.so" "${out[@]}" --check 2>"$work/error"; then exit 1; fi
grep -q 'stale or missing' "$work/error"
test "$(stat -c %Y "$work/desk/src/lib.dx")" = 1000000000
"$gen" "$lib.a" "${out[@]}"
"$gen" "$lib.so" "${out[@]}" --check
"$dx" check "$src/async.dx" --all --strict --borrow
for level in 0 2; do
    export DEOX_BINDINGS="$work/tasks-$level.rs"
    "$dx" build "$src/async.dx" "-O$level" --emit=staticlib --rust-bindings "$DEOX_BINDINGS" \
        -o "$work/tasks-$level.a"
    cargo rustc "${args[@]}" --bin host --features async-host -- -Clink-arg="$work/tasks-$level.a"
    "$sdk/debug/host"
done
