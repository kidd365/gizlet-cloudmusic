#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
runtime="$PWD/build/qa030/os-0.7.2"
version=2674ec6f8b68c5c485500af05d72b99d35d3416e
mkdir -p "$runtime"
(
    cd "$runtime"
    for name in gizlet_app.c gizlet_app.h gizlet_app_test.c; do
        if [[ ! -f $name ]]; then
            curl --fail --silent --show-error --location --max-time 45 \
                "https://raw.githubusercontent.com/gizlet/os/$version/runtime/$name" -o "$name.part"
            mv "$name.part" "$name"
        fi
    done
    sha256sum -c <<'SHA'
8d831b9562b8aaadb03e396ec3115198066dafd47e8d77bec31e7ff879b81834  gizlet_app.c
499a3db44843993a66204366bcfc6666d92ba009fcfe0f6521620e89ed17fd91  gizlet_app.h
9fc775d7050b238a49c22c623e2cca4e955bd92b4ad15174c6efbeca67bb66b7  gizlet_app_test.c
SHA
)
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$PWD/target}/media-fixture"
mkdir -p "$CARGO_TARGET_DIR"
fixture="$CARGO_TARGET_DIR/media-$(sha256sum scripts/media-fixture.c | cut -c1-16).o"
cc -std=gnu11 -I"$runtime" -fPIC -c scripts/media-fixture.c -o "$fixture"
cargo rustc --locked --bin gizlet-cloudmusic -- \
    -C "link-arg=$fixture" \
    -C link-arg=-Wl,--export-dynamic \
    -C link-arg=-Wl,--wrap=IsWindowHidden \
    -C link-arg=-Wl,--wrap=IsWindowFocused
python3 scripts/check-media.py "$CARGO_TARGET_DIR/debug/gizlet-cloudmusic"
