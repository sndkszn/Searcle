#!/bin/sh
# Builds the exe and the installer on Linux (mingw-w64 + NSIS).
# On Windows this is enough: cargo build --release, then makensis installer/searcle.nsi
set -e
cd "$(dirname "$0")"
T=x86_64-pc-windows-gnu
RUSTFLAGS="-C target-feature=+crt-static" cargo build --release --target $T $CARGO_EXTRA
mkdir -p dist
cp target/$T/release/Searcle.exe dist/
cp "$(find "${CARGO_HOME:-$HOME/.cargo}"/registry/src/*/webview2-com-sys-0.39.1/x64 -name WebView2Loader.dll | head -1)" dist/
makensis -V2 installer/searcle.nsi
