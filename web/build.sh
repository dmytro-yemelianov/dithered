#!/usr/bin/env bash
# Build the browser version into web/pkg (serve web/ with any static server).
# Needs: rustup target add wasm32-unknown-unknown, and wasm-bindgen-cli matching the
# wasm-bindgen crate version in Cargo.lock (cargo install wasm-bindgen-cli --version X).
set -euo pipefail
cd "$(dirname "$0")/.."
cargo build -p dithergl --lib --target wasm32-unknown-unknown --profile release-wasm
want=$(grep -A1 '^name = "wasm-bindgen"$' Cargo.lock | sed -n 's/version = "\(.*\)"/\1/p')
BINDGEN="${WASM_BINDGEN:-wasm-bindgen}"
have=$("$BINDGEN" --version | awk '{print $2}')
if [ "$want" != "$have" ]; then
  echo "wasm-bindgen CLI $have does not match the crate ($want): cargo install wasm-bindgen-cli --version $want" >&2
  exit 1
fi
"$BINDGEN" target/wasm32-unknown-unknown/release-wasm/dithergl.wasm --out-dir web/pkg --target web --no-typescript
ls -la web/pkg
