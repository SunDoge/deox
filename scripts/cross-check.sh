#!/usr/bin/env bash
# Run separately from verify: Zig builds libc/CRT archives on first use.
set -euo pipefail
compiler=target/debug/deox
dir=$(mktemp -d target/cross.XXXXXX)
trap 'rm -rf "$dir"' EXIT
zig version
verify_header() {
    local header
    header=$(llvm-readobj --file-headers "$1")
    grep -q "^Arch: $arch$" <<<"$header"
    grep -q "^Format: $format" <<<"$header"
}
run_42() {
    local status=0
    "$@" || status=$?
    test "$status" = 42
}
cat >"$dir/add.c" <<'C'
int add(int a, int b) { return a + b; }
C
cat >"$dir/main.dx" <<'DX'
extern "C" fn add(a:i32,b:i32)->i32;
fn main()->i32 { let n=add(-1,43); trace(n); n }
DX
"$compiler" targets >"$dir/targets"
while read -r triple rust; do
    if [[ $triple == Zig ]]; then continue; fi
    if [[ $triple == wasm32-* ]]; then continue; fi
    echo "Verifying $triple ($rust)"
    arch=${triple%%-*}
    case $triple in
        *-windows-*) format=COFF ;;
        *-macos) format=Mach-O ;;
        *) format=elf64 ;;
    esac
    "$compiler" build examples/owners.dx --target "$triple" -o "$dir/app"
    verify_header "$dir/app"
    "$compiler" build examples/gui.dx --target "$triple" -o "$dir/gui"
    verify_header "$dir/gui"
    "$compiler" build examples/ffi/math.dx --target "$rust" --emit=staticlib -O2 -o "$dir/libmath.a"
    verify_header "$dir/libmath.a"
    zig cc -target "$triple" tests/cross_ffi.c "$dir/libmath.a" -o "$dir/client"
    verify_header "$dir/client"
    if [[ $triple != *-linux-* ]]; then continue; fi
    zig cc -target "$triple" -c "$dir/add.c" -o "$dir/add.o"
    "$compiler" build "$dir/main.dx" --target "$rust" --test-trace --link "$dir/add.o" -o "$dir/ffi"
    verify_header "$dir/ffi"
    runner=()
    if [[ $arch != x86_64 ]]; then
        if ! command -v "qemu-$arch" >/dev/null; then
            echo "Skipping execution of $arch (qemu-$arch unavailable)"
            continue
        fi
        runner=("qemu-$arch")
        if [[ $triple == *-gnu ]]; then
            sysroot="${DEOX_SYSROOT_BASE:-/usr}/$arch-linux-gnu"
            if [[ ! -d $sysroot/lib ]]; then
                echo "Skipping execution of $triple (missing $sysroot/lib)"
                continue
            fi
            runner+=(-L "$sysroot")
        fi
    fi
    echo "Running $triple"
    run_42 "${runner[@]}" "$dir/app"
    run_42 "${runner[@]}" "$dir/gui" >"$dir/gui.out" 2>"$dir/gui.err"
    grep -Fxq 'Count: 42  Progress: 50.00%  Color: #FFACE0FF' "$dir/gui.out"
    grep -Eq '^\[DEBUG\] frame [0-9]+ ns$' "$dir/gui.err"
    run_42 "${runner[@]}" "$dir/client"
    run_42 "${runner[@]}" "$dir/ffi" >"$dir/trace"
    grep -qx 42 "$dir/trace"
done <"$dir/targets"
