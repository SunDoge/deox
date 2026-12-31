#!/usr/bin/env bash
set -euo pipefail
llvm-config --version
clang --version
for input in examples/pick.dx tests/run/*.dx; do
    echo "Verifying $input"
    target/debug/deox build "$input" --emit=llvm-ir | opt -passes=verify -disable-output
done
target/debug/deox build examples/pick.dx --emit=mir -o target/pick.mir
grep -q Branch target/pick.mir
grep -q Call target/pick.mir
target/debug/deox build examples/pick.dx --timings -o target/pick
status=0
./target/pick || status=$?
echo "pick exited with $status"
test "$status" -eq 42
target/debug/deox build examples/resources.dx --test-trace --emit=llvm-ir | opt -passes=verify -disable-output
target/debug/deox check examples/image.dx --strict
target/debug/deox build examples/image.dx --emit=llvm-ir | opt -passes=verify -disable-output
target/debug/deox build examples/hash.dx --emit=llvm-ir | opt -passes=verify -disable-output
target/debug/deox check examples/tokens.dx --strict
target/debug/deox build examples/tokens.dx --emit=llvm-ir | opt -passes=verify -disable-output
target/debug/deox build examples/comptime.dx --emit=llvm-ir | opt -passes=verify -disable-output
target/debug/deox build examples/async.dx --emit=llvm-ir | opt -passes=verify -disable-output
target/debug/deox check examples/trailing.dx --strict
target/debug/deox build examples/trailing.dx --emit=llvm-ir | opt -passes=verify -disable-output
target/debug/deox check examples/try.dx --strict
target/debug/deox build examples/try.dx --emit=llvm-ir | opt -passes=verify -disable-output
target/debug/deox check examples/owners.dx --strict
target/debug/deox build examples/owners.dx --emit=llvm-ir | opt -passes=verify -disable-output
target/debug/deox check examples/specialize.dx --strict
target/debug/deox build examples/specialize.dx --emit=llvm-ir | opt -passes=verify -disable-output
target/debug/deox check examples/modern.dx --borrow --strict
target/debug/deox build examples/modern.dx --emit=llvm-ir | opt -passes=verify -disable-output
target/debug/deox check examples/closures.dx --borrow --strict
target/debug/deox build examples/closures.dx --emit=llvm-ir | opt -passes=verify -disable-output
target/debug/deox test lib/str.dx
target/debug/deox test lib/utf8.dx
target/debug/deox test tests/std/streams.dx
target/debug/deox test tests/std/http.dx
target/debug/deox check examples/net.dx --all --strict --borrow
target/debug/deox check examples/println.dx --strict --borrow
target/debug/deox test lib/time.dx
target/debug/deox check examples/gui.dx --strict --borrow
target/debug/deox build examples/gui.dx --emit=llvm-ir | opt -passes=verify -disable-output
# The UI package and both entry points can be checked without the Plico checkout.
target/debug/deox test packages/plico/src/lib.dx
target/debug/deox test examples/plico/src/main.dx
target/debug/deox check examples/plico/src/main.dx --target wasm32-freestanding --all --strict --borrow
target/debug/deox check examples/plico/src/main.dx --profile release --all --strict --borrow
target/debug/deox test tests/stdlib.dx
