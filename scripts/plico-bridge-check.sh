#!/usr/bin/env bash
# Exercise a real button on the headless Plico tree. No window, file watcher
# or changes to the application-independent Plico checkout are needed.
set -euo pipefail
PYTHONPATH=scripts python -B -c 'import plico; plico.prepare(True)'
work=$(mktemp -d "$PWD/target/plico/bridge.XXXXXX")
trap 'rm -rf "$work"' EXIT
dx=target/debug/deox
gen=target/debug/deox-bindgen
example=examples/bridge/plico
cargo build --locked --manifest-path "$example/Cargo.toml" --target-dir target/plico/cargo
lib=target/plico/cargo/debug/libcontrols
mkdir -p "$work/app/src"
cp "$example/client.dx" "$work/app/src/main.dx"
printf '[dependencies]\ncontrols={path="../controls"}\n' > "$work/app/deox.toml"
"$gen" "$lib.so" -o "$work/controls"
"$gen" "$lib.a" -o "$work/controls" --check
"$dx" check "$work/app/src/main.dx" --all --strict --borrow
for ext in so a; do
    extra=()
    if [[ $ext == a ]]; then
        # Plico's text stack uses the system Fontconfig library.
        extra=(--link "$(pkg-config --variable=libdir fontconfig)/libfontconfig.so")
    fi
    "$dx" build "$work/app/src/main.dx" --link "$lib.$ext" "${extra[@]}" \
        --function-cache --cache-dir "$work/cache" -o "$work/run"
    status=0
    "$work/run" || status=$?
    test "$status" = 42
    echo "Plico $ext: two clicks, one stable button ID, Deox count $status"
done
