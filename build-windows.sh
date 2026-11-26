#!/usr/bin/env bash
# Cross-compile alphaterm for Windows from Linux and put it in dist/windows/ with its installer.
# Needs: rustup target add x86_64-pc-windows-gnu, and the mingw-w64-gcc package.
set -euo pipefail
cd "$(dirname "$0")"

cargo build --release --target x86_64-pc-windows-gnu
mkdir -p dist/windows
cp target/x86_64-pc-windows-gnu/release/alphaterm.exe dist/windows/
cp install.ps1 dist/windows/
echo "Windows build ready in dist/windows/ (alphaterm.exe + install.ps1)."
