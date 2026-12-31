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
    if grep -Eq '^[[:space:]]*#\[test\]' "$file"; then
        "$compiler" test "$file" "${options[@]}" --cache-dir target/std-cache
    fi
done
for file in examples/iter.dx examples/field_attrs.dx examples/json_stream.dx examples/json.dx examples/serde.dx examples/println.dx examples/net.dx examples/gui.dx examples/tokio/app.dx examples/async-http/app.dx; do
    "$compiler" check "$file" "${options[@]}" --all --strict --borrow
done
"$compiler" build examples/gui.dx "${options[@]}" --cache-dir target/std-cache -o target/std-gui
status=0
target/std-gui || status=$?
test "$status" -eq 42
