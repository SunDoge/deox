#!/usr/bin/env bash
# Keep a previously built driver for fast standard-library iteration.
set -euo pipefail
if [[ -z "${DEOX:-}" && ! -x target/debug/deox ]]; then
    cargo build --bin deox
fi
compiler="${DEOX:-target/debug/deox}"
mkdir -p target
options=(--std-dir lib)
shopt -s globstar
for file in lib/**/*.dx tests/stdlib.dx tests/std/*.dx; do
    if [[ $file == tests/std/system.dx && $(uname -s) != Linux ]]; then continue; fi
    if [[ $file == tests/std/thread.dx && $(uname -s) != Linux && $(uname -s) != Darwin ]]; then continue; fi
    if grep -Eq '^[[:space:]]*#\[test\]' "$file"; then
        "$compiler" test "$file" "${options[@]}" --cache-dir target/std-cache
    fi
done
if [[ $(uname -s) == Linux ]]; then
    "$compiler" check examples/dxgrep/main.dx "${options[@]}" --all --strict --borrow
fi
for file in examples/iter.dx examples/field_attrs.dx examples/json_stream.dx examples/json.dx examples/serde.dx examples/println.dx examples/net.dx examples/gui.dx examples/tokio/app.dx examples/async-http/app.dx; do
    "$compiler" check "$file" "${options[@]}" --all --strict --borrow
done
"$compiler" build examples/gui.dx "${options[@]}" --cache-dir target/std-cache -o target/std-gui
status=0
target/std-gui || status=$?
test "$status" -eq 42
