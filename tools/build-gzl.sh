#!/bin/sh
set -eu

app=$(CDPATH='' cd -- "$(dirname -- "$0")/.." && pwd)
target=aarch64-unknown-linux-gnu
runtime=${1:?Pass the extracted Gizlet OS Runtime directory}
runtime=$(CDPATH='' cd -- "$runtime" && pwd)
output=${2:-"$app/dist"}
python_bin=${PYTHON:-python3}
export CARGO_TARGET_DIR=${CARGO_TARGET_DIR:-"$app/target"}
mkdir -p -- "$CARGO_TARGET_DIR"
CARGO_TARGET_DIR=$(CDPATH='' cd -- "$CARGO_TARGET_DIR" && pwd)
linkdir="$CARGO_TARGET_DIR/gizlet-runtime-link"
mkdir -p -- "$linkdir"

raylib_so="$runtime/lib/libraylib.so.600"
test -f "$raylib_so" || { printf 'Missing %s\n' "$raylib_so" >&2; exit 1; }
ln -sfn -- "$raylib_so" "$linkdir/libraylib.so"

export GIZLET_RAYLIB_LIB="$linkdir"
if [ "$(uname -m)" = "aarch64" ] || [ "$(uname -m)" = "arm64" ]; then
    export CARGO_TARGET_AARCH64_UNKNOWN_LINUX_GNU_LINKER=${CARGO_TARGET_AARCH64_UNKNOWN_LINUX_GNU_LINKER:-cc}
else
    export CARGO_TARGET_AARCH64_UNKNOWN_LINUX_GNU_LINKER=${CARGO_TARGET_AARCH64_UNKNOWN_LINUX_GNU_LINKER:-aarch64-linux-gnu-gcc}
    export BINDGEN_EXTRA_CLANG_ARGS_aarch64_unknown_linux_gnu=${BINDGEN_EXTRA_CLANG_ARGS_aarch64_unknown_linux_gnu:--isystem /usr/aarch64-linux-gnu/include}
fi
separator=$(printf '\037')
export CARGO_ENCODED_RUSTFLAGS="${CARGO_ENCODED_RUSTFLAGS:+$CARGO_ENCODED_RUSTFLAGS$separator}-L${separator}native=$linkdir${separator}-C${separator}link-arg=-Wl,-rpath-link,$runtime/lib"

cd "$app"
cargo build --target "$target" --locked --release --features gizlet-os
cargo metadata --format-version 1 --filter-platform "$target" --locked \
    --features gizlet-os > "$CARGO_TARGET_DIR/cloudmusic-metadata.json"
release="$CARGO_TARGET_DIR/$target/release"
"$python_bin" tools/package.py "$release/gizlet-cloudmusic" \
    "$CARGO_TARGET_DIR/cloudmusic-metadata.json" "$output"
