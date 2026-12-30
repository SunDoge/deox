#!/usr/bin/env bash
set -euo pipefail
dir=$(mktemp -d target/wasm.XXXXXX)
trap 'rm -rf "$dir"' EXIT
dx=target/debug/deox
"$dx" build examples/wasm/wasi.dx --target wasm32-wasi -Os -o "$dir/wasi.wasm"
for example in owners modern async closures collections gui; do
    "$dx" build "examples/$example.dx" --target wasm32-wasi -O2 -o "$dir/$example.wasm"
    "$dx" build "examples/$example.dx" --target wasm32-wasi -O0 -o "$dir/$example-debug.wasm"
done
"$dx" build examples/restart.dx --target wasm32-wasi -O0 -o "$dir/restart-debug.wasm"
"$dx" build examples/restart.dx --target wasm32-wasi --profile debug -O2 -o "$dir/restart.wasm"
"$dx" build tests/wasm/output.dx --target wasm32-wasi -O2 -o "$dir/output.wasm"
python tests/wasm/wasi.py "$dir"/*.wasm
# Require the direct backend here so fallback cannot mask a broken worker.
for name in web wasi; do
    target=wasm32-freestanding
    if [[ $name == wasi ]]; then target=wasm32-wasi; fi
    cmd=("$dx" build "examples/wasm/$name.dx" --target "$target" --timings --cache-dir "$dir/cache")
    for level in 0 z; do
        "${cmd[@]}" "-O$level" -o "$dir/first" 2>"$dir/timing"
        grep -q 'LLVM wasm + LLD' "$dir/timing" || { cat "$dir/timing"; exit 1; }
        "${cmd[@]}" "-O$level" -o "$dir/second" 2>"$dir/timing"
        grep -q 'Wasm module cache hit' "$dir/timing"
        cmp "$dir/first" "$dir/second"
    done
    "${cmd[@]}" --zig zig -o "$dir/fallback" 2>"$dir/timing"
    grep -q 'Zig link' "$dir/timing"
    if [[ $name == wasi ]]; then
        python tests/wasm/wasi.py "$dir/fallback" "$dir/second"
    else
        node -e 'new WebAssembly.Module(require("fs").readFileSync(process.argv[1]))' "$dir/fallback"
    fi
done

# Replacing a link input must affect the next build even on an object hit.
cmd=("$dx" build examples/wasm/web.dx --emit wasm --timings --cache-dir "$dir/cache" --link "$dir/extra.o")
for n in 40 42; do
    echo "#[export] fn extra() -> i32 { $n }" >"$dir/extra.dx"
    "$dx" build "$dir/extra.dx" --target wasm32-freestanding --emit obj -o "$dir/extra.o"
    "${cmd[@]}" -o "$dir/linked" 2>"$dir/timing"
    node -e 'const m = new WebAssembly.Module(require("fs").readFileSync(process.argv[1]));
        const i = new WebAssembly.Instance(m, {env:{report:()=>0}});
        require("node:assert/strict").equal(i.exports.extra(), Number(process.argv[2]))' "$dir/linked" "$n"
done
grep -q 'Wasm source + object cache hit' "$dir/timing"
grep -q 'LLD wasm' "$dir/timing"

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
