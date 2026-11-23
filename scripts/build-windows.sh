#!/bin/bash
# Cross-builds the Windows 10/11 x64 binaries and the installer on macOS or Linux.
# One-time setup (zig is shared with scripts/build-linux.sh):
#   rustup target add x86_64-pc-windows-gnu
#   python3 -m venv /tmp/elitemic-zig && /tmp/elitemic-zig/bin/pip install cargo-zigbuild==0.24.0 ziglang==0.17.0
#   brew install makensis   (or apt install nsis)
set -euo pipefail
cd "$(dirname "$0")/.."
ZIG_VENV=${ZIG_VENV:-/tmp/elitemic-zig}
export PATH="$ZIG_VENV/bin:$HOME/.rustup/toolchains/stable-$(rustc -vV | sed -n 's/^host: //p')/bin:$PATH"
VERSION=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
TARGET=x86_64-pc-windows-gnu
mkdir -p target/windows-res dist/windows-x86_64
python3 -m ziglang rc /fo target/windows-res/elitemic.res packaging/windows/elitemic.rc
ELITEMIC_WIN_RES="$PWD/target/windows-res/elitemic.res" \
  cargo zigbuild --release --locked --target $TARGET -p elitemic-cli -p elitemic-gui -p elitemic-apo
cp target/$TARGET/release/{elitemic.exe,elitemic-gui.exe,elitemic_apo.dll} dist/windows-x86_64/
python3 scripts/pe-info.py dist/windows-x86_64/elitemic_apo.dll | grep exports
makensis -V2 -DVERSION="$VERSION" -DBIN="$PWD/dist/windows-x86_64" -DOUT="$PWD/dist/EliteMic-$VERSION-setup.exe" packaging/windows/elitemic.nsi
ls -la dist/windows-x86_64 "dist/EliteMic-$VERSION-setup.exe"
