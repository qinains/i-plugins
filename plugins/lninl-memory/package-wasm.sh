#!/bin/sh
set -eu

if [ "$#" -ne 2 ]; then
    printf '%s\n' 'Usage: sh package-wasm.sh PATH_TO_I_REPO OUTPUT.hplugin.zip' >&2
    exit 1
fi

app=$(cd "$1" && pwd)
root=$(cd "$(dirname "$0")" && pwd)
case "$2" in
    *.hplugin.zip) ;;
    *) printf '%s\n' 'Output must end in .hplugin.zip' >&2; exit 1 ;;
esac
mkdir -p "$(dirname "$2")"
out=$(cd "$(dirname "$2")" && pwd)/$(basename "$2")
if [ -e "$out" ] || [ -L "$out" ]; then
    printf '%s\n' 'Refusing to overwrite the output package' >&2
    exit 1
fi

stage=$(mktemp -d "${TMPDIR:-/tmp}/lninl-memory-package.XXXXXX")
cleanup() {
    for name in plugin.wasm manifest.json LICENSE; do
        if [ -f "$stage/$name" ]; then unlink "$stage/$name"; fi
    done
    rmdir "$stage"
}
trap cleanup EXIT

RUSTFLAGS="${RUSTFLAGS:-} -C link-arg=--max-memory=67108864" cargo build --locked --lib \
    --manifest-path "$root/wasm/Cargo.toml" --target-dir "$root/wasm/target" \
    --target wasm32-unknown-unknown --release
cp "$root/wasm/target/wasm32-unknown-unknown/release/lninl_memory_wasm.wasm" "$stage/plugin.wasm"
cp "$root/browser-manifest.json" "$stage/manifest.json"
cp "$root/../../LICENSE" "$stage/LICENSE"
cargo run --locked --manifest-path "$app/Cargo.toml" -p i-wasm-package \
    --features cli --bin i-plugin-pack -- "$stage" "$out"
cargo run --locked --manifest-path "$app/Cargo.toml" -p i-wasm-package \
    --features cli --bin i-plugin-check -- "$out"
printf '%s\n' "$out"
