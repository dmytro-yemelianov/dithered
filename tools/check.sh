#!/usr/bin/env bash
# Every check in one go: tests, rustfmt, clippy, the wasm32 build, cargo audit and pixel parity.
# Runs them all, prints the output of the ones that failed, and exits non-zero if any did.
#   tools/check.sh            (or `make check`)
# Parity needs the reference Apple GPU, so it is skipped elsewhere.
set -uo pipefail
cd "$(dirname "$0")/.." || exit 1
logs=$(mktemp -d)
trap 'rm -rf "$logs"' EXIT
failed=0

# run <name> <command...>: output goes to a log, the result to <name>.ok
run() {
  local name=$1
  shift
  if "$@" >"$logs/$name.log" 2>&1; then touch "$logs/$name.ok"; fi
}

# report <name...>
report() {
  local name
  for name in "$@"; do
    if [ -e "$logs/$name.ok" ]; then
      echo "ok      $name"
    else
      echo "FAILED  $name"
      tail -n 60 "$logs/$name.log" | sed 's/^/        /'
      failed=1
    fi
  done
}

# Cargo builds wait for each other's lock, so only checks that don't build run beside them.
run audit cargo audit &
run fmt cargo fmt --all --check
run clippy cargo clippy --workspace --all-targets --locked -- -D warnings
run wasm cargo check -p dithergl --lib --target wasm32-unknown-unknown --locked
run test cargo test --workspace --locked --no-fail-fast
wait
report fmt clippy wasm test audit
if [ "$(uname -sm)" = "Darwin arm64" ]; then
  run parity tools/parity/run.sh
  report parity
else
  echo "skipped parity (needs an Apple GPU)"
fi
exit "$failed"
