# Repository Guidelines

## Project Structure
- `crates/kernel` (`dither-kernel`): in-process microkernel. It holds services, commands with JSON Schema params, events, jobs and the supervisor. No app logic.
- `crates/core` (`dither-core`): pure logic with no GL, windowing or I/O: effects, palettes, k-means, presets, text overlays. Data lives in `crates/core/data/`.
- `crates/render` (`dither-render`): glow render pipeline and the GLSL sources (`crates/render/shaders/`).
- `crates/app` (`dithergl`): kernel services (`src/services/`), display host (`src/host.rs`), egui UI (`src/ui/`), hotkeys (`src/input.rs`), API server and MCP bridge (`src/api/`), wasm entry (`src/web.rs`), scripted runs (`src/script.rs`).
- `assets/`: images, shader assets (`.glsl` with a `.json` card), music. Only add assets whose licence allows it, and list them in `THIRD_PARTY.md`; reference large binaries instead of committing them.
- `web/`: browser shell and build script. `tools/`: pixel-parity check and headless-Chrome driver. `docs/api.md`: control API.
- `ios/`: the iPhone and iPad app, a Swift shell around the bundled web version (`ios/build.sh`; the Xcode project is generated).

## Build, Test, Run
- Run: `cargo run --release -p dithergl` (add `-- --api` for JSON-RPC on 127.0.0.1:47265).
- Test: `cargo test --workspace`. Lint: `make lint` (rustfmt + clippy, warnings are errors).
- Pixel parity: `make parity`. Run it after any change to shaders or `crates/render`; it is exact on Apple GPUs.
- Everything at once: `make check` (tests, lint, wasm check, `cargo audit`, parity). `make hooks` runs it before every push.
- Web: `make serve` (needs the wasm32 target and a matching `wasm-bindgen-cli`).
- Toolchain: Rust 1.88 (`rust-version` in `Cargo.toml`). eframe/egui are pinned to 0.33 for that reason.

## Architecture Rules
- Every user-facing action is a kernel command, declared with `CommandSpec` in the owning service. The UI, hotkeys, API, MCP and `window.dithergl.call` all go through it. Never mutate state from the UI directly.
- Services own their state. Others read it with typed queries (`Context::query`) or read-only commands, and change it only with commands. Notifications are events (`Context::publish`).
- Heavy work (decoding, k-means) runs in `Context::spawn` jobs; results come back as events. Keep the frame loop non-blocking.
- GPU work happens only in the display host. Services hand it data as `Arc` attachments on events (`source.loaded`, `overlay.quote`, …).
- `crates/core` and `crates/render` must keep compiling for `wasm32-unknown-unknown`. Gate native-only code (processes, files, audio) with `cfg(not(target_arch = "wasm32"))`.

## Coding Style
- rustfmt (`rustfmt.toml`, width 120), clippy clean. Names: crates/modules `snake_case`, types `CamelCase`, constants `UPPER_SNAKE`.
- One concern per file. Doc comments explain behaviour and any deliberate difference from the original Python version.

## Testing Guidelines
- Unit tests sit next to the code (`#[cfg(test)]`); golden-image tests are in `crates/core/tests/`.
- New commands: cover validation and the state change through a `Kernel` in a test.
- Visual changes: verify in the running app with `DITHERGL_SCRIPT` (screenshots or `expect` steps) and attach screenshots to the PR.

## Commits & Pull Requests
- Conventional Commits (`feat:`, `fix:`, `refactor:`, `test:`, `docs:`, `chore:`).
- PRs: clear description and rationale, linked issues, screenshots/video for UI or render changes. Checklist: `make check` passes.
