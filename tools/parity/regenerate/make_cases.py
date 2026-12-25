import json, sys
T = 1.5
cases = [{"name": f"mode{m}", "mode": m, "pixel": [256, 192], "scale": 3, "effects": {}, "time": T} for m in range(10)]
cases += [
 {"name": "crt", "mode": 1, "pixel": [256, 192], "scale": 3, "time": T, "effects": {"old_screen_enabled": True, "scanlines_enabled": True, "scanlines_mode": 1, "vignette_enabled": True, "noise_enabled": True}},
 {"name": "glitch", "mode": 3, "pixel": [256, 192], "scale": 3, "time": T, "effects": {"old_screen_enabled": True, "chromatic_aberration_enabled": True, "bloom_glow_enabled": True, "rf_interference_enabled": True, "vhs_tracking_enabled": True, "rolling_bars_enabled": True, "screen_flicker_enabled": True, "dropout_lines_enabled": True, "color_bleeding_enabled": True, "interlacing_enabled": True}},
 {"name": "matrix", "mode": 2, "pixel": [256, 192], "scale": 3, "time": T, "effects": {"old_screen_enabled": True, "pixel_separation_enabled": True, "pixel_separation_mode": 4, "pillow_enabled": True, "glass_enabled": True, "analog_enabled": True, "wiggling_enabled": True}},
 {"name": "portrait", "mode": 0, "pixel": [192, 256], "scale": 3, "time": T, "effects": {}},
]
json.dump(cases, open("cases.json", "w"), indent=1)
# Rust script: one block of steps per case
steps, f = [], 20
out = sys.argv[1]
for c in cases:
    steps += [
      {"frame": f, "call": "set_ui_visible", "params": {"visible": False}},
      {"frame": f, "call": "set_show_quote", "params": {"visible": False}},
      {"frame": f, "call": "set_pixel_size", "params": {"width": c["pixel"][0], "height": c["pixel"][1]}},
      {"frame": f, "call": "set_scale", "params": {"scale": c["scale"]}},
      {"frame": f, "call": "set_dither_mode", "params": {"mode": c["mode"]}},
      {"frame": f, "call": "reset_effects"},
    ]
    if c["effects"]:
        steps.append({"frame": f, "call": "set_effect_params", "params": {"values": c["effects"]}})
    steps += [
      {"frame": f + 25, "screenshot": f"{out}/{c['name']}_pixels.png", "region": "pixels"},
      {"frame": f + 25, "screenshot": f"{out}/{c['name']}_canvas.png", "region": "canvas", "max_width": 8192},
    ]
    f += 30
steps.append({"frame": f, "quit": True})
json.dump(steps, open("rust_script.json", "w"), indent=1)
