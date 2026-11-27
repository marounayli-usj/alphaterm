#!/usr/bin/env bash
# Cross-compile alphaterm for Windows from Linux and put it in dist/windows/ with its installers.
# Needs: rustup target add x86_64-pc-windows-gnu, and the mingw-w64-gcc package.
set -euo pipefail
cd "$(dirname "$0")"

cargo build --release --target x86_64-pc-windows-gnu
mkdir -p dist/windows
cp target/x86_64-pc-windows-gnu/release/alphaterm.exe dist/windows/
cp install.ps1 dist/windows/
if command -v makensis >/dev/null; then
    version=$(grep -m1 '^version' Cargo.toml | cut -d'"' -f2)
    makensis -V2 -DVERSION="$version" -DEXE="$PWD/dist/windows/alphaterm.exe" \
        -DOUTFILE="$PWD/dist/windows/alphaterm-$version-setup.exe" installer/alphaterm.nsi
    echo "Windows build ready in dist/windows/ (alphaterm-$version-setup.exe, alphaterm.exe, install.ps1)."
else
    echo "Windows build ready in dist/windows/ (alphaterm.exe + install.ps1)."
    echo "Install NSIS (sudo apt install nsis) to also build the setup wizard."
fi
