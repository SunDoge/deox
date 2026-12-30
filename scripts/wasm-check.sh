#!/usr/bin/env bash
set -euo pipefail
dir=$(mktemp -d target/wasm.XXXXXX)
trap 'rm -rf "$dir"' EXIT
dx=target/debug/deox
"$dx" build examples/wasm/wasi.dx --target wasm32-wasi -Os -o "$dir/wasi.wasm"
for example in owners modern async closures; do
    "$dx" build "examples/$example.dx" --target wasm32-wasi -O2 -o "$dir/$example.wasm"
done
python tests/wasm/wasi.py "$dir"/*.wasm

for name in web bridge; do
    file=examples/wasm/web.dx
    binding=web-bindings
    if [[ $name == bridge ]]; then
        file=tests/wasm/bridge.dx
        binding=bridge
    fi
    "$dx" build "$file" --emit=llvm-ir --target wasm32-freestanding | opt -passes=verify -disable-output
    "$dx" build "$file" --emit=js -o "$dir/$binding.mjs"
    "$dx" build "$file" --emit=ts -o "$dir/$binding.d.mts"
    for level in 0 2 s z; do
        "$dx" build "$file" --emit=wasm "-O$level" -o "$dir/$name$level.wasm"
    done
done
cp tests/wasm/{web.mjs,consumer.mts} "$dir"
cd "$dir"
node web.mjs
tsc --strict --noEmit --target es2022 --module nodenext --lib es2022,dom consumer.mts
