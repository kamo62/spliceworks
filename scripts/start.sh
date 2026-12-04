#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
cargo build --locked --offline --release --target wasm32-unknown-unknown
cp target/wasm32-unknown-unknown/release/spliceworks.wasm web/spliceworks.wasm
python3 scripts/serve.py "${1:-4173}"
