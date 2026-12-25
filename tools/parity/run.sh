#!/usr/bin/env bash
# Pixel parity: renders every case in steps.json and compares each frame with the
# reference images in reference/, which the Python renderer produced from the same
# decoded input (see regenerate/README.md). The error-diffusion scenes (ed_*) have no
# Python counterpart, and glitch_canvas differs from Python on purpose (colour bleeding no
# longer overwrites chromatic aberration); their references come from this app. Exits non-zero on any
# differing pixel.
#   tools/parity/run.sh            (from anywhere)
# The references come from an Apple GPU (Metal). Noise-based modes compute sin()
# differently on other GPUs, so small differences are expected there.
set -euo pipefail
cd "$(dirname "$0")/../.."
cargo build -q --release -p dithergl
DITHERGL_FIXED_TIME=1.5 DITHERGL_SCRIPT=tools/parity/steps.json RUST_LOG=warn,dithergl::script=info \
  target/release/dithergl --assets assets --image lisa.jpg
echo "parity: all frames identical"
