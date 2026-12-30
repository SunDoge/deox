#!/usr/bin/env bash
set -euo pipefail
revision=0f48fc63dad71364ad91c10c6de69cd56e7fc6da
src=target/tpde-src
if ! test -d "$src/.git"; then
    git clone --no-checkout https://github.com/tpde2/tpde.git "$src"
    git -C "$src" checkout --detach "$revision"
fi
test "$(git -C "$src" rev-parse HEAD)" = "$revision"
git -C "$src" submodule update --init --recursive --jobs 4
llvm_dir="$(llvm-config --cmakedir)"
export PATH=/usr/bin:/bin
cmake -S "$src" -B target/tpde-build -G Ninja \
    -DCMAKE_BUILD_TYPE=Release -DTPDE_INCLUDE_TESTS=OFF \
    -DLLVM_DIR="$llvm_dir"
cmake --build target/tpde-build --target tpde-llc -j "${JOBS:-4}"
