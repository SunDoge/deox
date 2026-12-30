#!/usr/bin/env bash
# Exercise the same compiler and runtime path developers opt into.
set -euo pipefail
tmp=$(mktemp -d target/asan.XXXXXX)
trap 'rm -rf "$tmp"' EXIT
for src in examples/owners.dx tests/memory/*.dx; do
    echo "Verifying memory operations in $src"
    for level in -O0 -O2; do
        target/debug/deox build "$src" --test-trace --sanitize=all "$level" -o "$tmp/app"
        status=0
        ASAN_OPTIONS=detect_leaks=1:halt_on_error=1 "$tmp/app" || status=$?
        test "$status" -eq 42
    done
done
