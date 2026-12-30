#!/usr/bin/env bash
set -euo pipefail
export DEOX="$PWD/target/debug/deox"
"$DEOX" check examples/tokio/app.dx --strict --borrow
for profile in dev release; do
    cargo run --locked --manifest-path examples/tokio/Cargo.toml --profile "$profile"
done
