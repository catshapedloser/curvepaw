#!/bin/bash
# Builds the Windows .exe from a Mac. Needs cargo-zigbuild. Keeps this
# computer's folder names out of the file.
set -euo pipefail
cd "$(dirname "$0")"
here="$PWD"
sep=$'\x1f'
export CARGO_ENCODED_RUSTFLAGS="--remap-path-prefix=$HOME=/home${sep}--remap-path-prefix=$here=/curvepaw"
export CFLAGS_x86_64_pc_windows_gnu="-ffile-prefix-map=$HOME=/home"
export CXXFLAGS_x86_64_pc_windows_gnu="$CFLAGS_x86_64_pc_windows_gnu"
(cd assets && python3 -m ziglang rc app.rc app.res 2>/dev/null || zig rc app.rc app.res)
cargo zigbuild --release --target x86_64-pc-windows-gnu
mkdir -p dist
cp target/x86_64-pc-windows-gnu/release/CurvePaw.exe README.md dist/
