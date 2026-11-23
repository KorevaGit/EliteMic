#!/bin/bash
# Cross-builds the Linux x86_64 binaries on macOS or Linux with cargo-zigbuild, against
# glibc 2.31 so they run on Mint 20 / Ubuntu 20.04 / Debian 11 and everything newer.
# One-time setup:
#   rustup target add x86_64-unknown-linux-gnu
#   python3 -m venv /tmp/elitemic-zig && /tmp/elitemic-zig/bin/pip install cargo-zigbuild==0.24.0 ziglang==0.17.0
set -euo pipefail
cd "$(dirname "$0")/.."
ZIG_VENV=${ZIG_VENV:-/tmp/elitemic-zig}
export PATH="$ZIG_VENV/bin:$HOME/.rustup/toolchains/stable-$(rustc -vV | sed -n 's/^host: //p')/bin:$PATH"
cargo zigbuild --release --locked --target x86_64-unknown-linux-gnu.2.31
ls -la target/x86_64-unknown-linux-gnu/release/{elitemic,elitemic-gui,elitemic-updater,libelitemic_ladspa.so}
