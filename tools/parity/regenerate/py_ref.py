"""Render ditherGL frames with the real Python DitherRenderer (headless) for parity checks.

usage: py_ref.py CASES.json OUTDIR   (run from the repo root; see run.sh)
Each case: {"name", "mode", "pixel": [w,h], "scale", "palette": "green/4", "effects": {...}, "time"}
Writes OUTDIR/<name>_pixels.png (canvas buffer) and OUTDIR/<name>_canvas.png (screen viewport).
"""
import json, sys
from pathlib import Path
import numpy as np
from PIL import Image
REPO = Path.cwd(); sys.path.insert(0, str(REPO)); sys.path.insert(0, str(REPO / "experiments/wasm_render"))
import moderngl
from dump_shaders import load_effect_modules
from modern_dither.assets.image_loader import create_opengl_texture, load_image_file
from modern_dither.rendering.renderer import DitherRenderer
from modern_dither.rendering.shaders import build_shaders_dict
from modern_dither.rendering.states import RenderState
from modern_dither.managers.effects_manager import EffectsState

class Headless:
    def __init__(self, ctx, screen):
        object.__setattr__(self, "_ctx", ctx); object.__setattr__(self, "screen", screen)
    def __getattr__(self, n): return getattr(self._ctx, n)
    def __setattr__(self, n, v): setattr(self._ctx, n, v)

cases = json.load(open(sys.argv[1])); out = Path(sys.argv[2]); out.mkdir(exist_ok=True)
pal = json.load(open(Path(sys.argv[1]).parent / "palettes.json"))
ctx = moderngl.create_standalone_context()
loader = load_effect_modules(ctx)
shaders = build_shaders_dict()
img, arr, aspect = load_image_file(str(Path(sys.argv[1]).parent / "assets" / "lisa.png"))
for c in cases:
    pw, ph = c["pixel"]; s = c["scale"]; W, H = pw * s, ph * s
    screen = ctx.simple_framebuffer((W, H))
    r = DitherRenderer(Headless(ctx, screen), shaders, pw, ph); r.set_resolution()
    colors = np.array(pal["color_grade"]["palettes"][c.get("palette", "green/4")]["colors"], dtype="f4")
    r.set_palette(colors)
    rs = RenderState(); rs.image_texture = create_opengl_texture(ctx, img, arr); rs.image_aspect = aspect
    rs.dither_mode = c.get("mode", 0); rs.show_quote = False
    eff = EffectsState()
    for k, v in c.get("effects", {}).items(): setattr(eff, k, v)
    frames = c.get("frames", 1)
    for _ in range(frames):
        r.render_frame((W, H), c.get("time", 0.0), rs, eff, None, viewport_info={"size": (W, H), "offset": (0, 0)}, border_info=None)
    ctx.finish()
    px = np.frombuffer(r.pixel_framebuffer.read(components=3, alignment=1), np.uint8).reshape(ph, pw, 3)[::-1]
    Image.fromarray(px).save(out / f"{c['name']}_pixels.png")
    sc = np.frombuffer(screen.read(components=3, alignment=1), np.uint8).reshape(H, W, 3)[::-1]
    Image.fromarray(sc).save(out / f"{c['name']}_canvas.png")
    print("py", c["name"])
