#!/usr/bin/env bash
# A headless application and integration checks for both C import modes.
set -euo pipefail
dx=target/debug/deox
gen=target/debug/deox-bindgen
app=examples/graphics/src/main.dx
out="$PWD/target/graphics"
mkdir -p "$out"

render() {
    local input=$1 dir=$2
    shift 2
    "$dx" build "$input" --cache-dir "$dir/cache" "$@" -o "$dir/render"
    (cd "$dir" && ./render)
}

if [[ ${1:-} != check ]]; then
    render "$app" "$out" --function-cache
    echo "target/graphics/poster.png"
    exit
fi

work=$(mktemp -d "$out/check.XXXXXXXX")
trap 'rm -rf "$work"' EXIT
cache=(--cache-dir "$work/cache")
"$dx" check "$app" --all --borrow --strict "${cache[@]}"
"$dx" build "$app" --emit llvm-ir "${cache[@]}" | opt -passes=verify -disable-output
for mode in --function-cache --sanitize=all; do
    "$dx" test packages/graphics/tests/render.dx "${cache[@]}" "$mode"
done
render "$app" "$work" -O0
mv "$work/poster.png" "$work/expected.png"
for mode in --function-cache --sanitize=all -O2; do
    render "$app" "$work" "$mode"
    cmp "$work/expected.png" "$work/poster.png"
done

# A generated package carries native link inputs. Its client no longer
# needs either the header generator or pkg-config.
generate() {
    "$gen" --header pango/pangocairo.h --pkg-config pangocairo \
        --symbol cairo_image_surface_create,cairo_surface_destroy,cairo_create,cairo_destroy \
        --symbol pango_cairo_create_layout,pango_layout_set_text,pango_layout_get_pixel_extents \
        --symbol g_object_unref,CAIRO_FORMAT_ARGB32,PangoRectangle \
        --nonnull-return cairo_image_surface_create,cairo_create -o "$work/raw" "$@"
}
generate
generate --check
mkdir -p "$work/client/src"
printf '[dependencies]\nraw = { path = "../raw" }\n' > "$work/client/deox.toml"
cat > "$work/client/src/main.dx" <<'DX'
import raw;
import std::core;
import std::ffi;

fn main() -> i32 {
    let image = raw::cairo_image_surface_create(raw::CAIRO_FORMAT_ARGB32(), 240, 80);
    let ctx = raw::cairo_create(image);
    let core::Option::Some(text) = raw::pango_cairo_create_layout(ctx) else {
        raw::cairo_destroy(ctx);
        raw::cairo_surface_destroy(image);
        return 1;
    };
    raw::pango_layout_set_text(text, c"Deox 中文", -1);
    let mut ink = raw::PangoRectangle(0, 0, 0, 0);
    let mut logical = raw::PangoRectangle(0, 0, 0, 0);
    raw::pango_layout_get_pixel_extents(text, ffi::as_mut_ptr(&mut ink), ffi::as_mut_ptr(&mut logical));
    raw::g_object_unref(ffi::cast::<()>(text));
    raw::cairo_destroy(ctx);
    raw::cairo_surface_destroy(image);
    if ink.width > 0 && logical.height > 0 { 0 } else { 2 }
}
DX
PKG_CONFIG=/missing DEOX_BINDGEN_CLANG=/missing "$dx" build "$work/client/src/main.dx" -o "$work/client-demo"
"$work/client-demo"

# Import exactly the graphics package from a private, disposable local
# monorepo. No network or access to the user's own remotes is needed.
export DEOX_HOME="$work/home"
export GIT_CONFIG_NOSYSTEM=1 GIT_CONFIG_GLOBAL=/dev/null
repo="$work/remote"
git init --quiet --template= -b main "$repo"
mkdir -p "$repo/packages" "$work/app"
cp -R packages/graphics "$repo/packages/"
echo unused >"$repo/other.txt"
git -C "$repo" config uploadpack.allowFilter true
git -C "$repo" add packages other.txt
git -C "$repo" -c user.name=Deox -c user.email=test@example.org commit -qm snapshot
cp -R examples/graphics/src "$work/app/"
sed '/^graphics =/d' examples/graphics/deox.toml > "$work/app/deox.toml"
"$dx" add graphics --git "file://$repo" --subdir packages/graphics --manifest-path "$work/app/deox.toml"
mv "$repo" "$work/unavailable"
"$dx" fetch --manifest-path "$work/app/deox.toml" --offline --locked
render "$work/app/src/main.dx" "$work" --offline --locked
cmp "$work/expected.png" "$work/poster.png"
echo "Cairo, Pango, generated bindings and sparse Git package checks passed"
