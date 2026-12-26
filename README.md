# ditherGL

ditherGL is a retro display simulator. It reduces images, videos and live shaders to small
palettes with 17 dither modes, among them real error diffusion (Floyd-Steinberg, Atkinson,
Stucki and others), then puts them on an emulated CRT, VHS tape or LCD: scanlines, bloom,
chromatic aberration, tape tracking, afterglow, burn-in and more.

It is written in Rust. The same code runs on the desktop (macOS, Linux, Windows) and in
the browser (WebAssembly + WebGL2), with no runtime dependencies. On the desktop, ffmpeg
is used as an external program for video playback and recording. In the browser, the
`<video>` element and MediaRecorder do that job, so recordings download as MP4 or WebM.
**Try it: <https://dmytro-yemelianov.github.io/dithered/>**, also on a phone or tablet.

It is a port of an earlier Python version (not in this repository) and reproduces its frames
pixel for pixel, apart from the differences listed below.

```
cargo run --release -p dithergl                        # desktop app
cargo run --release -p dithergl -- --api               # + JSON-RPC on 127.0.0.1:47265
cargo run --release -p dithergl -- mcp                 # MCP stdio bridge for agents
make serve                                             # browser build at http://127.0.0.1:8080
```

Options: `--assets DIR` (default `./assets`), `--image NAME` (default `lisa.jpg`), `--api`,
`--port N`, `--token T`. Settings can also come from an optional `dithergl.json`
(`pixel_width`, `pixel_height`, `scale`, `assets_dir`, `api`, `keybindings`) and from
`DITHERGL_*` environment variables. Keybindings use the Python app's combo syntax, for
example `{"keybindings": {"toggle_ui": ["CTRL+U"], "quit": []}}`. Settings > Save writes
them there; in the browser they are kept in `localStorage`.

On a phone or tablet the web version has tabs and one docked panel instead of windows. One
finger moves the picture and two zoom it. View > Hide Interface leaves only the picture; a tap
brings the interface back. On iPhone and iPad, Share > Add to Home Screen opens it without
Safari's bars. It needs a connection to load.

`dithergl.json` is read from the working directory, and recordings go to `demo_recordings/`
there. The packaged macOS app uses `~/Library/Application Support/ditherGL/dithergl.json`
(unless the working directory has one) and `~/Movies/ditherGL`. If the file or its token can't
be read, the control API stays off until you pass `--token`.

Keys: `Space` dither mode, `P` palette mode, `Shift+P` adaptive palette, `N`/`B`/`M`
next/previous/random image, `F1` UI, `F2` quotes, `F3` screen effects, `F4`–`F7`, `F10`,
`F12` single effects, `F8` record, `F9` pause, `F11` fullscreen, `Ctrl+0`–`Ctrl+9`
presets, `W`/`A`/`S`/`D` and `-`/`=` pan and zoom, `0` reset view, `Q`/`Esc` quit. You can
rebind keys in Settings and save them. The mouse drags to pan and the wheel zooms. Drop
images, videos, shaders or audio on the window, or use File > Open, to load your own
files. This works in the browser too.

## iPhone and iPad app

`ios/` holds an app around the web version: the files are inside it, so it works without a
network. Recordings are saved in its folder in the Files app and offered to Photos and other apps.
It needs Xcode, `brew install xcodegen` and the web build's tools; Swift code is in `ios/App`.

```sh
xcrun devicectl list devices                              # the id of a connected iPhone or iPad
DITHERGL_TEAM=<Apple team id> ios/build.sh install <id>   # build, sign and install
ios/build.sh test <simulator id>                          # the tests (xcrun simctl list devices)
```

With a free Apple account the installed app stops opening after 7 days: install it again. The
App Store and TestFlight need the paid Apple Developer Program.

## Dither modes

The Palette panel lists them; `set_dither_mode` takes the index and `get_state` returns the
names. Presets use the indices, which stay as they were in the Python app.

| Index | Mode | Where |
|---|---|---|
| 0, 6, 7 | Floyd-Steinberg (noise), Atkinson (noise), Burkes (noise) | GPU |
| 1, 2 | Bayer 4x4, Bayer 8x8 (ordered) | GPU |
| 3, 4, 5 | Blue Noise, Halftone, Random | GPU |
| 8 | Pattern-based (5 patterns, `,` and `.`) | GPU |
| 9 | None (nearest colour) | GPU |
| 10–16 | Floyd-Steinberg, Atkinson, Burkes, Sierra (3-row), Sierra Lite, Stucki, Jarvis-Judice-Ninke, all "(error diffusion)" | CPU |

The fragment shader handles each pixel on its own, so modes 0, 6 and 7 are per-pixel noise
thresholds that only borrow the names. They come 1:1 from the Python app, and the pixel-parity
references depend on them. Modes 10–16 are the real algorithms:
1. The GPU draws the fitted, zoomed and panned source without quantising it.
2. The frame is read back, diffused on the CPU against the 16-colour palette
   (`dither_core::diffusion`, kernels as data) and uploaded.
3. The rest of the pipeline (overlays, history buffers, screen effects) runs as usual.

Colours are matched the same way as in the shader (Euclidean distance on the raw values), so
a palette looks the same in every mode. The letterbox stays black and takes no error. Two
options, set in the Palette panel or with `set_diffusion`:
- serpentine scanning (on by default): every other row runs right to left, which breaks up
  diagonal artefacts;
- diffusion amount (0–1, default 1): 0 is plain nearest colour.

Cost of the diffusion alone (Apple M5, release, 16 colours, any kernel; the scan is
sequential, so it does not get faster with more cores):

| Canvas | Per changed frame |
|---|---|
| 192×256 or 256×192 (default) | 0.6 ms |
| 1024×768 | 9.5 ms |
| 4096×4096 (the maximum) | 205 ms |

A frame whose source, view, palette and options have not changed reuses the last result, a
GPU copy. A still image therefore costs nothing extra. Video, shader assets and zoom or pan
animation are diffused on every frame. With a shader asset this adds about 1.1 ms per frame
at the default size and 10 ms at 1024×768. A 4096×4096 canvas drops to 4–5 fps while
its source changes. The diffusion runs on the frame thread, in the browser too, where it is
slower: the wasm build has no SIMD. `cargo test -p dither-core --release --test diffusion --
--nocapture --include-ignored` prints the timings.

## Architecture: a microkernel in one process

```
                ┌───────────────────── dither-kernel ──────────────────────┐
 UI (egui) ───► │ command routes + JSON Schema validation · events (pulses) │ ◄─── API / MCP / page scripts
 hotkeys        │ jobs (threads; inline on wasm) · supervisor (restart)     │
                └──┬──────────┬──────────┬──────────┬──────────┬────────┬───┘
                 state     palette    assets    presets    quotes …   system
                   │          │  k-means job │ decode job
                   └──────────┴─── events (source.loaded, …) ───► display host (eframe + glow renderer)
```

- **`crates/kernel`** (`dither-kernel`): QNX-style message passing, inside one process so it
  also runs on wasm.
  - A call is validated against the command's JSON Schema and gets exactly one reply.
  - Events are queued and delivered after the call (pulses).
  - Payloads such as decoded images are shared as `Arc` attachments without copying (the
    counterpart of shared memory).
  - Background jobs run on threads (inline on wasm).
  - A supervised service that panics is rebuilt from its factory.
  - A service that calls itself through a chain gets `BUSY` instead of deadlocking.
- **`crates/core`** (`dither-core`): pure logic with no GL and no I/O, unit-tested.
  - Effect state and the tape-artefact animation.
  - Palettes and adaptive k-means (about 1.5 ms on lisa.jpg).
  - Error-diffusion dithering (seven kernels, serpentine scan).
  - The 26 presets.
  - Bitmap font, quote strip and overlay menu rendering.
- **`crates/render`** (`dither-render`): the render pipeline on `glow`. The same GLSL
  sources run as GLSL 330 on the desktop and GLSL ES 3.00 on WebGL2.
- **`crates/app`** (`dithergl`):
  - The services: state, palette, assets, presets, quotes, menu, video, recorder, audio
    and system.
  - The display host (eframe), the egui panels and the hotkeys.
  - The JSON-RPC server, the MCP bridge and the wasm entry point.

Every user action is a command, so the mouse, hotkeys, panels, JSON-RPC, MCP and
`window.dithergl.call()` in the browser all run the same code. `commands.list` lists
every command with its schema. To add a feature, add a service or a command to one (see
`crates/app/src/services/`), and the UI and the API pick it up from the kernel.

## Control API

See [docs/api.md](docs/api.md). JSON-RPC 2.0 at `POST /rpc` and `GET /health`:
- loopback only, unless a token is set;
- no `Origin` header, and `application/json` only.

Every mutating command replies with the new `get_state`, with its own reply in `result`. In the browser:
`await window.dithergl.call("apply_preset", {name: "VHS Tape"})`.

## Speed

Measured on an Apple M5 (macOS, 120 Hz vsync). Each run used the same scenario: start,
apply "VHS Tape", render 600 frames, quit. The ranges are over three runs. The Python
column is the last Python version (not in this repository), run through an equivalent
in-process driver.

| | Python | Rust (`--release`) |
|---|---|---|
| Start to first frame (warm) | 0.65–0.83 s | 0.13–0.16 s |
| Whole run, CPU time (user + sys) | 1.2–1.6 s | 0.62–0.67 s |
| Instructions retired | 12.7 G | 4.5 G |
| Peak memory (RSS) | 281 MB | 160 MB |
| Frame work, GPU finished (mean) | 2.1–2.4 ms | 1.7–1.9 ms |

The frame time includes the same GPU shaders in both versions, so the gap there is small.
The Rust gains are on the CPU side: startup, per-frame overhead and memory. Adaptive
k-means takes 1.5 ms instead of about 38 ms. `DITHERGL_BENCH=1` prints the startup and
frame statistics.

## Testing

```
make check       # everything below except the two web checks, plus the wasm32 build and cargo audit
make hooks       # run `make check` before every push from this clone (skip once: --no-verify)
make test        # cargo test --workspace: kernel, core (golden images, presets, k-means), app
make lint        # rustfmt + clippy
make parity      # frames vs reference images from the Python renderer (exact on Apple GPUs),
                 # plus error-diffusion scenes and glitch_canvas with references from this app
node tools/web_check.mjs --out /tmp/w   # drive the web build in headless Chrome
node tools/touch_check.mjs --out /tmp/t # the same with touch gestures, in the size of a phone
```

`DITHERGL_SCRIPT=steps.json` runs scripted steps in-process: calls, screenshots,
`expect` comparisons with reference images, and quit, each on a frame number (see
`crates/app/src/script.rs`). Other variables:
- `DITHERGL_FIXED_TIME=1.5` freezes shader time, so frames are deterministic.
- `DITHERGL_PANELS=display,effects` (or `all`) opens panels at startup.

CI (`.github/workflows/ci.yml`) runs fmt, clippy, the tests, `cargo audit` and the web build on every
pull request. It also renders the parity scenes with Mesa llvmpipe and compares them with
`tools/parity/reference-llvmpipe/`, so rendering regressions fail the PR. macOS and Windows
are tested after merges, including an MCP stdio check. Parity with the original Python
renderer (`make parity`, exact on Apple GPUs) remains a local check.

The web version is published by `.github/workflows/pages.yml` after every push to main.

Releases: pushing a tag like `v0.1.0` runs `.github/workflows/release.yml`. It builds Linux
(x86_64), Windows (x86_64), macOS (universal) and web packages, each with the runtime
assets, and publishes them as a GitHub release. The macOS package holds `ditherGL.app`
(universal, built by `packaging/macos/make-app.sh`, with the assets inside the bundle). It
is signed ad hoc but not notarized, so clear the download quarantine before the first launch
with `xattr -dr com.apple.quarantine ditherGL.app`. The command-line entry points are inside
the bundle: `ditherGL.app/Contents/MacOS/dithergl mcp`. On Windows, `dithergl.exe` carries
the icon and opens no console window; started from a terminal, it prints its log there. The
icons are drawn by code: `packaging/make-icons.sh` regenerates them.

The web build needs `rustup target add wasm32-unknown-unknown` and `wasm-bindgen-cli`
matching the `wasm-bindgen` version in `Cargo.lock`. `web/build.sh` checks the version.
On Linux, audio needs `libasound2-dev`.

## Differences from the Python version

Python bugs that were fixed rather than ported are listed in each module's docs. The main
ones:
- The canvas fits the window, and the window opens at canvas × scale.
- Presets no longer push the view off-centre.
- HiDPI is handled consistently.
- Wheel-up magnifies.
- The tape artefacts actually animate.
- A video can be dismissed by loading another source.
- Recording "resume" resumes, and a recording in progress is finalised at quit.
- The viewport border pattern was dropped: its `patternLibrary.json` never existed.
- Colour bleeding keeps chromatic aberration, analog artifacts and chroma shift, and pixel
  separation masks it; it used to overwrite all of them. The `glitch_canvas` parity reference
  therefore comes from this app.
- Photos are turned upright by their EXIF orientation.
- Audio tracker formats (`.mod`, `.xm`, `.s3m`, `.it`) are not supported.

## License

Licensed under the [Apache License, Version 2.0](LICENSE). [THIRD_PARTY.md](THIRD_PARTY.md) lists the
bundled files that come from others, with their authors and licences.
