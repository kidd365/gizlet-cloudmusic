#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
export CARGO_TARGET_DIR=${CARGO_TARGET_DIR:-"$PWD/target"}
lib="$PWD/build/runtime-v0.7.2/lib"
export GIZLET_RAYLIB_LIB="$CARGO_TARGET_DIR/gizlet-runtime-link"
test -e "$GIZLET_RAYLIB_LIB/libraylib.so"
export CARGO_TARGET_AARCH64_UNKNOWN_LINUX_GNU_LINKER=aarch64-linux-gnu-gcc
export BINDGEN_EXTRA_CLANG_ARGS_aarch64_unknown_linux_gnu="-isystem /usr/aarch64-linux-gnu/include"
separator=$(printf '\037')
export CARGO_ENCODED_RUSTFLAGS="-L${separator}native=$GIZLET_RAYLIB_LIB${separator}-C${separator}link-arg=-Wl,-rpath-link,$lib"
test_binary=$(cargo test --features gizlet-os --target aarch64-unknown-linux-gnu --locked --release --no-run --message-format=json | python3 -c 'import json,sys; print(next(row["executable"] for row in map(json.loads,sys.stdin) if row.get("executable") and row["profile"]["test"]))')
qemu-aarch64 "$lib/ld-linux-aarch64.so.1" --library-path "$lib" "$test_binary" "$@"
