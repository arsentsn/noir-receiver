#!/bin/sh
# Builds dist/Noir-Receiver.exe for 64-bit Windows, from a Mac or Linux:
#   rustup target add x86_64-pc-windows-gnu && brew install mingw-w64
# On Windows itself, `cargo build --release` is enough.
set -eu
cd "$(dirname "$0")"
cargo build --release --locked --target x86_64-pc-windows-gnu
mkdir -p dist
cp target/x86_64-pc-windows-gnu/release/NoirReceiver.exe dist/Noir-Receiver.exe
echo "built windows/dist/Noir-Receiver.exe"
