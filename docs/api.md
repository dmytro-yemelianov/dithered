# Control API

ditherGL exposes its kernel commands, one command set, through four transports:

| Transport | For | How |
|---|---|---|
| In-process | the UI, hotkeys, scripted runs | `host.send(...)` / `Kernel::call`; `DITHERGL_SCRIPT` steps |
| JSON-RPC 2.0 over HTTP | any program | `POST http://127.0.0.1:47265/rpc` |
| MCP (stdio) | AI agents: Claude Code, Claude Desktop, other MCP clients | `dithergl mcp` |
| Browser | page scripts and browser agents (web build) | `await window.dithergl.call(method, params)` |

Every call is validated against the command's JSON Schema in the kernel, then handled by
the service that owns the command. Transport calls run on the frame loop: server threads
queue them and the app runs the queue each frame, so a `screenshot` returns the frame
just rendered. Code: `crates/app/src/api/` (transports) and `crates/app/src/services/`
(commands).

## Enable the server

The server is off by default. Enable it with a flag, an environment variable or the config:

```bash
dithergl --api                     # or: cargo run --release -p dithergl -- --api
DITHERGL_API_ENABLED=1 dithergl
# log: Control API listening on http://127.0.0.1:47265/rpc (77 commands)
```

In `dithergl.json`:

```json
{"api": {"enabled": true, "host": "127.0.0.1", "port": 47265, "token": ""}}
```

Also available as `--port`/`--token` and as the variables `DITHERGL_API_PORT`,
`DITHERGL_API_HOST` and `DITHERGL_API_TOKEN`. The Python-era names `MODERN_DITHER_API_*`
still work. If the port is taken, the app keeps running and logs
`Control API not started`.

## Use it from an agent (MCP)

Start the app with the API enabled, then register the bridge once:

```bash
claude mcp add dithergl -- /path/to/dithergl mcp
```

Every command becomes a tool with its JSON Schema as `inputSchema`. Read-only commands
are marked `readOnlyHint`. `screenshot` comes back as an MCP image block, so the agent
can see the result. The bridge accepts `--url` and `--token`, or the `DITHERGL_API_URL`
and `DITHERGL_API_TOKEN` environment variables.

## Use it over HTTP

```bash
curl -s -H 'Content-Type: application/json' \
  -d '{"jsonrpc":"2.0","id":1,"method":"apply_preset","params":{"name":"Classic CRT TV"}}' \
  http://127.0.0.1:47265/rpc
```

- `commands.list` returns every command with its description, parameter schema and
  `mutates` flag.
- `GET /health` returns `{"ok": true, "commands": N}`.
- Batches and notifications (requests without an `id`) follow JSON-RPC 2.0.
- Every action (a mutating command) replies with the new `get_state`, plus the command's own
  reply, if it has one, in `result` (for example the settings of `recording_settings` or the
  entry of `add_asset`), so one call shows
  its effect. Queries reply with their own data.

Errors use JSON-RPC codes:

| Code | Meaning |
|---|---|
| `-32601` | Unknown command |
| `-32602` | Invalid parameters. `error.data` often lists valid values, e.g. `{"available": [...]}` |
| `-32000` | The command failed |
| `-32001` | A service called itself through a chain of messages (busy) |
| `-32700` | The request body is not valid JSON |
| `-32600` | Not a valid JSON-RPC request |

`screenshot` takes `region`:
- `window`: the whole window, without the UI.
- `canvas`: the visible image area.
- `pixels`: the dithered canvas at its own resolution, before screen effects.

## Commands

`?` marks an optional parameter. This table is generated from `commands.list`.

| Command | Params | Kind | Description |
|---|---|---|---|
| `add_asset` | `data`?: string, `load`?: boolean, `name`?: string, `path`?: string | action | Add a file to the assets (listed as opened/<name>) from base64-encoded bytes ('data') or, in the desktop app, a file path ('path'), then load it unless 'load' is false. Images, videos, shaders (a .json card is stored for its shader) and audio. Re-adding a name replaces the file. Replies with the new asset entry. |
| `apply_preset` | `name`: string (one of 26) | action | Apply a display preset: resets every parameter, then applies the preset's values (resolution, scale, palette, dithering, effects). |
| `apply_shader_preset` | `name`: string | action | Apply a preset from the active shader's card. |
| `audio_control` | `action`: play / stop / pause / resume / toggle / toggle_loop, `name`?: string | action | Play (an audio asset or file given as 'name', else resume or replay the last track), stop, pause, resume, toggle play/pause, or toggle_loop. |
| `audio_status` | — | query | Audio output state, current track, playing/paused, loop, volume, position and duration (seconds). |
| `calculate_adaptive_palette` | — | action | Extract a palette from the current image and switch to it (same as Shift+P). |
| `cycle_dither_mode` | `step`?: integer | action | Next (or previous) dithering algorithm. |
| `cycle_palette_mode` | — | action | Next palette mode; entering Adaptive computes it if needed. |
| `cycle_pattern` | `step`?: integer | action | Next/previous pattern of the Pattern-based dither mode (only while that mode is active). |
| `cycle_pixel_separation` | — | action | Cycle pixel separation modes. |
| `cycle_scanlines` | — | action | Cycle scanlines: Off, Light, Intensive. |
| `get_state` | — | query | Current image, dither and palette mode, canvas size, scale, enabled effects, UI visibility and recording status. |
| `keybindings` | `action`?: string (one of 74) | query | Every keyboard action with its label, the command and params it runs, its keys, its default keys, whether it was changed and its conflicts; plus all conflicts, unsaved changes ('dirty'), where save_settings writes and the fixed keys (pan, zoom, overlay menu). |
| `list_assets` | — | query | Images, videos, shaders and audio that load_asset accepts. |
| `list_effects` | — | query | Every effect with its enabled flag and strength (if it has one). |
| `list_presets` | — | query | Display presets that apply_preset accepts. |
| `load_asset` | `name`: string | action | Load an image, video or shader asset by file name (see list_assets). |
| `load_image_bytes` | `data`: string, `name`: string | action | Load an image from base64-encoded file bytes (drag and drop, uploads). |
| `menu_back` | — | action | Go up one menu level. |
| `menu_confirm` | — | action | Activate the selected item (Enter): enter a submenu, cycle an option, go back, quit… |
| `menu_cycle_option` | `delta`?: integer | action | Change the selected option item's value. |
| `menu_load_json` | `json`: string | action | Replace the menu sets with JSON (a set object or a list of sets). |
| `menu_navigate` | `direction`: up / down | action | Move the menu selection (PageUp/PageDown). |
| `menu_select` | — | action | Activate the selected item (the panel's Select button). |
| `menu_set` | `name`: string | action | Choose a menu set by name. |
| `menu_set_visible` | `visible`: boolean | action | Show or hide the overlay menu. |
| `menu_settings` | `autoplay`?: boolean, `autoplay_speed`?: integer, `autoplay_with_recording`?: boolean, `calendar`?: boolean, `calendar_compact`?: boolean, `refresh_header`?: boolean, `style`?: object, `wordart`?: boolean | action | Menu appearance and behaviour. |
| `menu_state` | — | query | The overlay menu: visibility, items, selection, menu sets and style. |
| `menu_toggle` | — | action | Show or hide the overlay menu. |
| `navigate_assets` | `direction`: next / prev / random | action | Load the next, previous or a random asset. |
| `palette_state` | — | query | Palette mode, the active 16 colours and the available palettes. |
| `pan` | `dx`: number, `dy`: number | action | Move the view by a fraction of the image (eased). Positive dx moves the content left, positive dy down. |
| `quit` | — | action | Close the application. |
| `quote_control` | `action`: next / prev | action | Show the next or previous quote. |
| `quote_settings` | `duration`?: integer, `enabled`?: boolean, `order`?: sequential / random, `scroll_dwell`?: integer, `scroll_enabled`?: boolean, `scroll_speed`?: integer | action | Quote timing and scrolling. duration and dwell are in ticks (60 per second). |
| `quote_state` | — | query | The quote strip: current quote, quote sets, timing and scroll settings. |
| `recording` | `action`: start / stop / pause / resume / toggle / toggle_pause / open_folder | action | Start, stop, pause, resume or toggle recording the canvas to the output folder (toggle_pause flips pause; open_folder shows the output folder). Replies with recording_status. |
| `recording_settings` | `format`?: mp4 / gif / png_sequence, `fps`?: integer, `max_duration`?: integer, `output_dir`?: string, `quality`?: low / medium / high / ultra, `recording_mode`?: ffmpeg / frames | action | Change recording settings (used by the next recording; max_duration applies at once). Replies with the settings and the available presets, formats and modes. |
| `recording_status` | — | query | Recording state: status (stopped/recording/paused), duration, remaining, frame_count, fps, quality, format, recording_mode, output_path, queue_size, ffmpeg_active, error. In the browser also mime and bytes while recording, and last_size and last_mime of the last download. |
| `refresh_assets` | — | action | Re-scan the asset folders. |
| `reset_effects` | — | action | Turn every effect off and restore default strengths. |
| `reset_keybindings` | `action`?: string (one of 74) | action | Restore the default keys of one action, or of every action when 'action' is omitted. |
| `reset_view` | — | action | Reset zoom and pan. |
| `save_settings` | — | action | Save the changed keybindings: the 'keybindings' section of dithergl.json on the desktop (other keys are kept), localStorage in the browser. |
| `screenshot` | `max_width`?: integer, `region`?: window / canvas / pixels | query | PNG of the current frame as base64. region 'window' is the whole window without the UI; 'canvas' is only the visible image area; 'pixels' is the dithered canvas at its own resolution, before screen effects. |
| `services` | — | query | Kernel services and how often the supervisor restarted each. |
| `set_adaptive_colors` | `count`: 1 / 2 / 4 / 8 / 16 / 32 / 64 | action | Number of colours the adaptive palette extracts. |
| `set_color_grade` | `base`?: integer, `bits`?: 1 / 2 / 4 / 8 | action | Colour-grade base colour index and/or bit depth (switches to Color-grade mode). |
| `set_diffusion` | `serpentine`?: boolean, `strength`?: number | action | Options of the error-diffusion dither modes (10 and up): serpentine scanning (every other row right to left) and strength, the share of each pixel's error passed on (0 = nearest colour, 1 = full diffusion). Omitted options keep their values. |
| `set_dither_mode` | `mode`: integer | action | Select the dithering algorithm by index, 0-16 (names in get_state). 10 and up are error diffusion (options: set_diffusion). |
| `set_easing` | `speed`: number | action | How fast zoom and pan follow their targets (per second). |
| `set_effect` | `enabled`: boolean, `name`: string, `strength`?: number | action | Enable or disable an effect and optionally set its strength. Most screen effects only show while 'old_screen' (the master toggle) is enabled. |
| `set_effect_params` | `values`: object | action | Set raw effect parameters by field name (e.g. scanlines_mode, matrix_spacing). |
| `set_famous_palette` | `index`: integer | action | Pick a famous palette by index (switches to Famous mode). |
| `set_keybinding` | `action`: string (one of 74), `force`?: boolean, `keys`: array | action | Bind an action to key combos (replacing its keys). A combo used by another action or a fixed key is refused with the conflicts in error.data, unless force is true, which moves it here. Applies at once; save_settings keeps it. |
| `set_palette_mode` | `mode`: integer | action | Select the palette mode by index (names in get_state). |
| `set_palette_selection` | `selection`: object | action | Replace the whole palette selection (used by presets). |
| `set_pan` | `x`: number, `y`: number | action | Set the pan target (eased). |
| `set_pattern` | `id`: integer | action | Pattern used by the Pattern-based dither mode. |
| `set_pixel_size` | `height`: integer, `width`: integer | action | Set the dither canvas resolution in pixels. |
| `set_quote_set` | `name`: string | action | Choose a quote set by name (see quote_state). |
| `set_scale` | `scale`: integer | action | Set how many screen pixels each canvas pixel covers (resizes the window). |
| `set_shader_input` | `asset`: string or null, `channel`: integer | action | Bind an image asset to iChannel1..3 of the active shader asset ('asset' null unbinds it); the shader is rebuilt with its current control values. |
| `set_shader_uniform` | `name`: string, `value`: any | action | Set a control of the active shader asset (number, or array for vectors). |
| `set_show_quote` | `visible`: boolean | action | Show or hide the quote strip. |
| `set_ui_visible` | `visible`: boolean | action | Show or hide the interface. |
| `set_volume` | `volume`: number | action | Music volume, 0 (silent) to 1. |
| `set_zoom` | `zoom`: number | action | Set the zoom level (eased). Zoom above 1 shows the image smaller. |
| `shader_state` | — | query | The active shader asset: its card (controls, presets) and current control values. |
| `toggle_effect` | `name`: string | action | Flip an effect on or off. |
| `toggle_fullscreen` | — | action | Toggle fullscreen. |
| `toggle_quotes` | — | action | Show or hide the quote strip (F2). |
| `toggle_ui` | — | action | Show or hide the interface. |
| `video_control` | `action`: string (one of 8), `speed`?: number, `time`?: number | action | Control the playing video: play, pause, toggle, restart, stop (pause and rewind), toggle_loop, seek (to 'time' seconds) or speed (set 'speed', 0.1 to 4). |
| `video_status` | — | query | The open video: name, playing, loop, speed, time, duration, fps, frame, frames, width, height, aspect. |
| `view_state` | — | query | Canvas size, scale, dither mode, zoom/pan, UI flags and every effect parameter. |
| `zoom` | `factor`: number | action | Multiply the zoom by a factor (eased). Zoom above 1 shows the image smaller. |

## Security

- The server binds to `127.0.0.1` and refuses a non-loopback address unless a token is set.
- Requests must be `application/json`, carry no `Origin` header, and use a loopback `Host`,
  so a web page can't drive the app, whether by a cross-site POST or by DNS rebinding.
- With a token, every request needs `Authorization: Bearer <token>`.
- Bodies over 1 MiB are refused with 413 before they are read, and at most 64 connections
  are served at once.

## Adding a command

Declare it with `CommandSpec` in the `commands()` of the service that owns the state, and
handle it in that service's `handle()`. The kernel validates the parameters, so the
handler gets checked input with the defaults filled in. The UI, hotkeys, JSON-RPC, MCP
and the browser API pick it up automatically. Test it through a `Kernel` in the
service's tests.
