.PHONY: run run-api test lint parity check hooks web serve

run:
	cargo run --release -p dithergl

run-api:
	cargo run --release -p dithergl -- --api

test:
	cargo test --workspace

lint:
	cargo fmt --all --check
	cargo clippy --workspace --all-targets -- -D warnings

parity:
	tools/parity/run.sh

# Everything CI checks and pixel parity; needs cargo-audit and the wasm32 target.
check:
	tools/check.sh

# Runs `make check` before every push from this clone.
hooks:
	git config core.hooksPath tools/hooks

web:
	web/build.sh

serve: web
	python3 -m http.server 8080 --bind 127.0.0.1 --directory web
