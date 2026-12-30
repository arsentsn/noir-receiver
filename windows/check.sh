#!/bin/sh
# Everything about the Windows receiver that can be checked without Windows: the version, the core's
# tests, protocol-test.py against its CLI, and the whole app compiled for Windows.
set -eu
cd "$(dirname "$0")"
mac=$(sed -n 's/^public let ReceiverVersion = "\([^"]*\)".*/\1/p' ../Receiver.swift)
win=$(sed -n 's/^version = "\([^"]*\)".*/\1/p' Cargo.toml | head -1)
[ "$mac" = "$win" ] || { echo "Receiver.swift says $mac, Cargo.toml says $win" >&2; exit 1; }
cargo test --locked
cargo build --locked --bin noir-receiver-cli
../protocol-test.py target/debug/noir-receiver-cli
cargo clippy --locked --target x86_64-pc-windows-gnu -- -D warnings
./build.sh
echo "windows/check.sh: all passed"
