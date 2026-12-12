#!/usr/bin/env bash
set -euo pipefail

cd "$(dirname "$0")/.."
app=$(pwd)
python_bin=${PYTHON:-python3}
mode=${1:-}
if [[ $# -gt 0 ]]; then
    shift
fi

RUNTIME_TAG="v0.7.2"
RUNTIME_URL="https://gizlet.io/assets/releases/${RUNTIME_TAG}/runtime/gizlet-runtime-1.sqfs"
RUNTIME_SHA256="b3bfdc4f0072b35de80be190325494f916864f7f9c841d9ea685e746ebe47bf1"

ensure_runtime() {
    if [[ -n ${GIZLET_RUNTIME_DIR:-} ]]; then
        printf '%s\n' "$GIZLET_RUNTIME_DIR"
        return 0
    fi
    local cache_root="${app}/build/runtime-${RUNTIME_TAG}"
    local sqfs="${app}/build/gizlet-runtime-1-${RUNTIME_TAG}.sqfs"
    if [[ -f "${cache_root}/lib/libraylib.so.600" ]]; then
        printf '%s\n' "$cache_root"
        return 0
    fi
    mkdir -p "${app}/build"
    if [[ ! -f "$sqfs" ]]; then
        curl -fsSL -o "${sqfs}.tmp" "$RUNTIME_URL"
        mv "${sqfs}.tmp" "$sqfs"
    fi
    printf '%s  %s\n' "$RUNTIME_SHA256" "$sqfs" | sha256sum -c - >&2
    rm -rf "$cache_root"
    unsquashfs -no-xattrs -no-progress -d "$cache_root" "$sqfs" lib >&2
    printf '%s\n' "$cache_root"
}

case "$mode" in
    run)
        cargo build --locked "$@"
        target_dir=${CARGO_TARGET_DIR:-"$app/target"}
        "$python_bin" tools/assets.py "$target_dir/debug"
        export RAYUI_WINDOW=${RAYUI_WINDOW:-640x480}
        exec cargo run --locked "$@"
        ;;
    build)
        cargo build --locked "$@"
        target_dir=${CARGO_TARGET_DIR:-"$app/target"}
        "$python_bin" tools/assets.py "$target_dir/debug"
        ;;
    test)
        exec cargo test --locked "$@"
        ;;
    package)
        if [[ $# -gt 0 ]]; then
            for target in "$@"; do
                if [[ "$target" != "aarch64-unknown-linux-gnu" ]]; then
                    printf 'Unsupported target %s: CloudWave packages for Gizlet OS (aarch64-unknown-linux-gnu) for native TLS EAPI streaming and Runtime 1 background audio.\n' "$target" >&2
                    exit 2
                fi
            done
        fi
        runtime_dir=$(ensure_runtime)
        exec sh tools/build-gzl.sh "$runtime_dir" "$app/dist"
        ;;
    *)
        printf '%s\n' 'Usage: scripts/dev.sh {run|build|test|package} [arguments]' >&2
        exit 2
        ;;
esac
