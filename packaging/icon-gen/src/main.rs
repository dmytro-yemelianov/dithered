//! Draws the ditherGL app icon and writes the files the packages use.
//!
//! The icon is a beige CRT monitor on a dark tile. Its screen shows a synthwave sunset in a
//! small palette, reduced with 8x8 ordered (Bayer) dithering and drawn with scanlines, as the
//! app does to images; the tile behind the monitor is dithered too. Everything is computed,
//! so the files can be regenerated exactly: run `packaging/make-icons.sh`.
//!
//! Usage: `icon-gen <repo-root> <iconset-dir>`. It writes, under the repository:
//! - `packaging/icon/icon_<size>.png`: the icon with a small margin (Windows, Linux, web);
//! - `packaging/icon/icon_macos_<size>.png`: the icon on Apple's grid (an 824 px tile with a
//!   shadow on a 1024 px canvas), which the Dock expects;
//! - `packaging/windows/dithergl.ico`, `web/favicon.png` and the Home Screen icons `web/icon-<size>.png`;
//!
//! and the macOS `.iconset` in `<iconset-dir>`, for `iconutil -c icns`.

use std::path::Path;

/// Side of the master image; the smaller sizes are reduced from it.
const MASTER: usize = 1024;
/// Samples per pixel side, which smooth the outlines of the shapes.
const SS: usize = 4;
/// Size, in master pixels, of the dithered pixels of the screen and the monitor.
const CELL: usize = 8;
/// Size of the dithered pixels of the tile behind the monitor.
const BG_CELL: usize = 16;

const BAYER8: [[u8; 8]; 8] = [
    [0, 32, 8, 40, 2, 34, 10, 42],
    [48, 16, 56, 24, 50, 18, 58, 26],
    [12, 44, 4, 36, 14, 46, 6, 38],
    [60, 28, 52, 20, 62, 30, 54, 22],
    [3, 35, 11, 43, 1, 33, 9, 41],
    [51, 19, 59, 27, 49, 17, 57, 25],
    [15, 47, 7, 39, 13, 45, 5, 37],
    [63, 31, 55, 23, 61, 29, 53, 21],
];

// The palettes (sRGB), darkest first.
const TILE: [u32; 4] = [0x0e0b1f, 0x1b1538, 0x2c2152, 0x45306e];
const BODY: [u32; 6] = [0x4a4033, 0x7a6c55, 0xa8977a, 0xcfc09f, 0xece0c2, 0xfff7e3];
const BEZEL: [u32; 4] = [0x15111c, 0x241e2e, 0x3a3246, 0x574c66];
const SKY: [u32; 6] = [0x0d0626, 0x1c0a42, 0x33106a, 0x55168a, 0x7c1c97, 0xa3249a];
const SUN: [u32; 5] = [0xff2a6d, 0xff5e57, 0xff9346, 0xffc93c, 0xfff27a];
const GROUND: [u32; 3] = [0x12062a, 0x1d0a3d, 0x2c0f52];
const GRID: [u32; 3] = [0x1e5f8f, 0x2aa6d6, 0x5cf0ff];
const SWATCHES: [u32; 4] = [0xff2a6d, 0xff9346, 0xffc93c, 0x2aa6d6];
const STAR: u32 = 0xfff0fa;
const HORIZON: u32 = 0xff6f91;
const LED: u32 = 0x5dff8f;

/// Direction towards the light (top, slightly left), for the bevels.
const LIGHT: (f32, f32) = (-0.45, -0.893);

type Rgb = [f32; 3];
/// Premultiplied linear RGBA.
type Px = [f32; 4];

/// A rounded rectangle in tile units (0..1 across the tile): centre, half size, corner radius.
#[derive(Clone, Copy)]
struct RRect {
    cx: f32,
    cy: f32,
    hw: f32,
    hh: f32,
    r: f32,
}

impl RRect {
    /// Signed distance (negative inside).
    fn sd(&self, x: f32, y: f32) -> f32 {
        let qx = (x - self.cx).abs() - self.hw + self.r;
        let qy = (y - self.cy).abs() - self.hh + self.r;
        qx.max(qy).min(0.0) + qx.max(0.0).hypot(qy.max(0.0)) - self.r
    }

    /// Outward normal, from the gradient of the distance.
    fn normal(&self, x: f32, y: f32) -> (f32, f32) {
        let e = 1e-3;
        let dx = self.sd(x + e, y) - self.sd(x - e, y);
        let dy = self.sd(x, y + e) - self.sd(x, y - e);
        let l = dx.hypot(dy).max(1e-9);
        (dx / l, dy / l)
    }

    fn top(&self) -> f32 {
        self.cy - self.hh
    }

    fn left(&self) -> f32 {
        self.cx - self.hw
    }
}

const TILE_SHAPE: RRect = RRect { cx: 0.5, cy: 0.5, hw: 0.5, hh: 0.5, r: 0.2237 };
const BODY_SHAPE: RRect = RRect { cx: 0.5, cy: 0.455, hw: 0.385, hh: 0.315, r: 0.075 };
const BEVEL: f32 = 0.024;
const RECESS: RRect = RRect { cx: 0.5, cy: 0.405, hw: 0.315, hh: 0.228, r: 0.055 };
const GLASS: RRect = RRect { cx: 0.5, cy: 0.405, hw: 0.290, hh: 0.204, r: 0.07 };
const BASE: RRect = RRect { cx: 0.5, cy: 0.858, hw: 0.22, hh: 0.028, r: 0.028 };
/// The stand between the body and the base: top and bottom edge, half widths there.
const NECK: (f32, f32, f32, f32) = (0.76, 0.835, 0.085, 0.115);
/// The power light on the front of the body: centre and radius.
const LED_POS: (f32, f32, f32) = (0.80, 0.70, 0.016);
/// Screen layout, as fractions of the glass height: horizon, sun centre, sun radius.
const HORIZON_V: f32 = 0.64;
const SUN_V: f32 = 0.54;
const SUN_R: f32 = 0.33;
/// Rows of the sun (counted up from the horizon) left out to make its stripes.
const SUN_GAPS: [isize; 5] = [1, 2, 4, 7, 11];
/// Rows of the ground grid (counted down from the horizon).
const GRID_ROWS: [isize; 4] = [2, 5, 9, 14];

fn srgb_to_linear(c: f32) -> f32 {
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

fn linear_to_srgb(c: f32) -> f32 {
    if c <= 0.003_130_8 {
        c * 12.92
    } else {
        1.055 * c.powf(1.0 / 2.4) - 0.055
    }
}

fn lin(hex: u32) -> Rgb {
    [hex >> 16, hex >> 8, hex].map(|c| srgb_to_linear((c & 0xff) as f32 / 255.0))
}

fn lins(hexes: &[u32]) -> Vec<Rgb> {
    hexes.iter().copied().map(lin).collect()
}

fn smoothstep(a: f32, b: f32, x: f32) -> f32 {
    let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn scale(c: Rgb, k: f32) -> Rgb {
    c.map(|v| v * k)
}

/// Lightens `c` towards white by `a` (a "screen" blend with white).
fn lighten(c: Rgb, a: f32) -> Rgb {
    c.map(|v| v + (1.0 - v) * a)
}

fn mix(a: Rgb, b: Rgb, t: f32) -> Rgb {
    [0, 1, 2].map(|k| a[k] + (b[k] - a[k]) * t)
}

fn over(dst: Px, src: Px) -> Px {
    let k = 1.0 - src[3];
    [0, 1, 2, 3].map(|i| src[i] + dst[i] * k)
}

/// The Bayer threshold (0..1) of cell (`i`, `j`).
fn bayer(i: usize, j: usize) -> f32 {
    (f32::from(BAYER8[j % 8][i % 8]) + 0.5) / 64.0
}

/// Ordered dithering along a palette ramp: `t` in 0..=1 picks a place between two
/// neighbouring colours, and the threshold `thr` picks one of them.
fn ramp(pal: &[Rgb], t: f32, thr: f32) -> Rgb {
    let s = t.clamp(0.0, 1.0) * (pal.len() - 1) as f32;
    let i = (s.floor() as usize).min(pal.len() - 2);
    if s - i as f32 > thr {
        pal[i + 1]
    } else {
        pal[i]
    }
}

/// A few stars, at fixed pseudo-random cells.
fn is_star(i: usize, j: usize) -> bool {
    let h = (i as u32).wrapping_mul(0x9e37_79b1) ^ (j as u32).wrapping_mul(0x85eb_ca77);
    let h = (h ^ (h >> 15)).wrapping_mul(0x2c1b_3c6d);
    (h >> 24) < 7
}

struct Palettes {
    tile: Vec<Rgb>,
    body: Vec<Rgb>,
    bezel: Vec<Rgb>,
    sky: Vec<Rgb>,
    sun: Vec<Rgb>,
    ground: Vec<Rgb>,
    grid: Vec<Rgb>,
    swatches: Vec<Rgb>,
    star: Rgb,
    horizon: Rgb,
    led: Rgb,
}

impl Palettes {
    fn new() -> Self {
        Self {
            tile: lins(&TILE),
            body: lins(&BODY),
            bezel: lins(&BEZEL),
            sky: lins(&SKY),
            sun: lins(&SUN),
            ground: lins(&GROUND),
            grid: lins(&GRID),
            swatches: lins(&SWATCHES),
            star: lin(STAR),
            horizon: lin(HORIZON),
            led: lin(LED),
        }
    }
}

/// One layout of the icon on the 1024 px master canvas.
struct Icon {
    /// Empty border around the tile, in master pixels.
    margin: f32,
    /// Draw a drop shadow under the tile (part of Apple's icon grid).
    shadow: bool,
}

impl Icon {
    fn side(&self) -> f32 {
        MASTER as f32 - 2.0 * self.margin
    }

    fn to_unit(&self, p: f32) -> f32 {
        (p - self.margin) / self.side()
    }

    fn to_px(&self, u: f32) -> f32 {
        self.margin + u * self.side()
    }

    /// Centre, in tile units, of the `cs`-pixel cell that holds master pixel `p`.
    fn cell_centre(&self, p: usize, cs: usize) -> f32 {
        self.to_unit(((p / cs) as f32 + 0.5) * cs as f32)
    }

    fn render(&self, pal: &Palettes) -> Vec<Px> {
        let n = (SS * SS) as f32;
        let mut img = vec![[0.0; 4]; MASTER * MASTER];
        for py in 0..MASTER {
            for px in 0..MASTER {
                let mut sum = [0.0; 4];
                for j in 0..SS {
                    for i in 0..SS {
                        let sx = px as f32 + (i as f32 + 0.5) / SS as f32;
                        let sy = py as f32 + (j as f32 + 0.5) / SS as f32;
                        let c = self.sample(pal, sx, sy, px, py);
                        for k in 0..4 {
                            sum[k] += c[k];
                        }
                    }
                }
                img[py * MASTER + px] = sum.map(|v| v / n);
            }
        }
        img
    }

    /// The colour at sample (`sx`, `sy`) of master pixel (`px`, `py`).
    fn sample(&self, pal: &Palettes, sx: f32, sy: f32, px: usize, py: usize) -> Px {
        let (x, y) = (self.to_unit(sx), self.to_unit(sy));
        let mut out = [0.0; 4];
        if self.shadow {
            let d = TILE_SHAPE.sd(x, y - 0.012);
            out = over(out, [0.0, 0.0, 0.0, 0.5 * (1.0 - smoothstep(-0.025, 0.03, d))]);
        }
        if TILE_SHAPE.sd(x, y) > 0.0 {
            return out;
        }
        let c = self.paint(pal, x, y, px, py);
        over(out, [c[0], c[1], c[2], 1.0])
    }

    /// The colour of a point inside the tile.
    fn paint(&self, pal: &Palettes, x: f32, y: f32, px: usize, py: usize) -> Rgb {
        // Shading is decided per cell, so the monitor is made of dithered "pixels" while
        // its outlines stay smooth.
        let (ux, uy) = (self.cell_centre(px, CELL), self.cell_centre(py, CELL));
        let thr = bayer(px / CELL, py / CELL);
        if GLASS.sd(x, y) <= 0.0 {
            return self.screen(pal, x, y, px, py);
        }
        if RECESS.sd(x, y) <= 0.0 {
            // The wall around the glass is recessed: lit at the bottom, shaded at the top.
            let (nx, ny) = RECESS.normal(ux, uy);
            let shade = -(nx * LIGHT.0 + ny * LIGHT.1);
            return ramp(&pal.bezel, 0.5 + 0.45 * shade, thr);
        }
        if BODY_SHAPE.sd(x, y) <= 0.0 {
            return self.front(pal, x, y, ux, uy, thr);
        }
        let (top, bottom, w0, w1) = NECK;
        if (top..=bottom).contains(&y) {
            let f = (y - top) / (bottom - top);
            if (x - 0.5).abs() <= w0 + (w1 - w0) * f {
                // In the shadow of the body at the top, darker on the right.
                let fc = ((uy - top) / (bottom - top)).clamp(0.0, 1.0);
                let side = (ux - 0.5) / (w0 + (w1 - w0) * fc);
                return ramp(&pal.body, 0.22 + 0.3 * fc - 0.12 * side, thr);
            }
        }
        if BASE.sd(x, y) <= 0.0 {
            return ramp(&pal.body, raised(&BASE, ux, uy, 0.5, 0.42), thr);
        }
        self.tile(pal, x, y, px, py)
    }

    /// The front of the monitor: bevelled body, vents, palette swatches, power light.
    fn front(&self, pal: &Palettes, x: f32, y: f32, ux: f32, uy: f32, thr: f32) -> Rgb {
        let (lx, ly, lr) = LED_POS;
        let d_led = (x - lx).hypot(y - ly);
        if d_led <= lr {
            let spec = (x - lx + lr * 0.35).hypot(y - ly + lr * 0.35) < lr * 0.35;
            return if spec { lighten(pal.led, 0.7) } else { pal.led };
        }
        for vy in [0.676, 0.70, 0.724] {
            let vent = RRect { cx: 0.255, cy: vy, hw: 0.085, hh: 0.0065, r: 0.0065 };
            if vent.sd(x, y) <= 0.0 {
                return pal.body[0];
            }
        }
        for (n, &c) in pal.swatches.iter().enumerate() {
            let sw = RRect { cx: 0.5 + (n as f32 - 1.5) * 0.034, cy: 0.70, hw: 0.012, hh: 0.012, r: 0.003 };
            if sw.sd(x, y) <= 0.0 {
                return c;
            }
        }
        let face = 0.76 - 0.2 * (uy - BODY_SHAPE.top()) / (2.0 * BODY_SHAPE.hh);
        let c = ramp(&pal.body, raised(&BODY_SHAPE, ux, uy, face, BEVEL), thr);
        // The light's glow on the case.
        let glow = 1.0 - smoothstep(0.0, 0.04, d_led - lr);
        mix(c, lighten(pal.led, 0.2), 0.55 * glow)
    }

    /// The tile behind the monitor: dark, lighter at the top and around the screen.
    fn tile(&self, pal: &Palettes, x: f32, y: f32, px: usize, py: usize) -> Rgb {
        let (cx, cy) = (self.cell_centre(px, BG_CELL), self.cell_centre(py, BG_CELL));
        let r = ((cx - 0.5) * 1.15).hypot((cy - 0.42) * 1.5) / 0.62;
        let glow = (1.0 - r).max(0.0);
        let t = 0.12 + 0.42 * (1.0 - cy) + 0.55 * glow * glow;
        let c = ramp(&pal.tile, t, bayer(px / BG_CELL, py / BG_CELL));
        // Contact shadow under the base.
        let s = ((x - 0.5) / 0.27).hypot((y - 0.89) / 0.03);
        scale(c, 1.0 - 0.55 * (1.0 - smoothstep(0.5, 1.0, s)))
    }

    /// The picture on the glass: a dithered sunset with scanlines and a vignette.
    fn screen(&self, pal: &Palettes, x: f32, y: f32, px: usize, py: usize) -> Rgb {
        let (i, j) = (px / CELL, py / CELL);
        let thr = bayer(i, j);
        let left = self.to_px(GLASS.left());
        let top = self.to_px(GLASS.top());
        let (w, h) = (2.0 * GLASS.hw * self.side(), 2.0 * GLASS.hh * self.side());
        let (ccx, ccy) = ((i as f32 + 0.5) * CELL as f32, (j as f32 + 0.5) * CELL as f32);
        let v = (ccy - top) / h;
        let horizon_row = ((top + HORIZON_V * h) / CELL as f32) as isize;
        let k = horizon_row - j as isize;
        let mut c = if k > 0 {
            let (sun_x, sun_y, sun_r) = (left + 0.5 * w, top + SUN_V * h, SUN_R * h);
            if (ccx - sun_x).hypot(ccy - sun_y) <= sun_r && !SUN_GAPS.contains(&k) {
                ramp(&pal.sun, (sun_y + sun_r - ccy) / (2.0 * sun_r), thr)
            } else if v < 0.42 && is_star(i, j) {
                pal.star
            } else {
                ramp(&pal.sky, v / HORIZON_V, thr)
            }
        } else if k == 0 {
            pal.horizon
        } else {
            let below = -k;
            let depth = (ccy - (top + HORIZON_V * h)) / ((1.0 - HORIZON_V) * h);
            // A fan of lines from the vanishing point: line `n` is `n * below / 2` cells off
            // centre, and as wide as its step per row so that it stays unbroken.
            let dx = (ccx - (left + 0.5 * w)) / CELL as f32;
            let step = below as f32 * 0.5;
            let n = (dx / step).round().clamp(-4.0, 4.0);
            let on_line = GRID_ROWS.contains(&below) || (dx - n * step).abs() < 0.5 + n.abs() * 0.25;
            if on_line {
                ramp(&pal.grid, 0.25 + 0.75 * depth, thr)
            } else {
                ramp(&pal.ground, 1.0 - depth, thr)
            }
        };
        if py % CELL >= CELL - 2 {
            c = scale(c, 0.42); // scanlines
        }
        let (gu, gv) = ((x - GLASS.cx) / GLASS.hw, (y - GLASS.cy) / GLASS.hh);
        scale(c, 1.0 - 0.5 * smoothstep(0.55, 1.3, gu * gu * 0.8 + gv * gv)) // vignette
    }
}

/// Shade for a raised, bevelled shape at (`x`, `y`): `face` on the flat front, and lit or
/// shaded by the direction of the edge within `bevel` of the outline.
fn raised(shape: &RRect, x: f32, y: f32, face: f32, bevel: f32) -> f32 {
    if shape.sd(x, y) > -bevel {
        let (nx, ny) = shape.normal(x, y);
        0.6 + 0.4 * (nx * LIGHT.0 + ny * LIGHT.1)
    } else {
        face
    }
}

/// Area-average resampling weights from `from` to `to` pixels: per output pixel, the source
/// pixels it covers and their shares.
fn weights(from: usize, to: usize) -> Vec<Vec<(usize, f32)>> {
    let scale = from as f64 / to as f64;
    (0..to)
        .map(|o| {
            let (a, b) = (o as f64 * scale, (o + 1) as f64 * scale);
            (a.floor() as usize..(b.ceil() as usize).min(from))
                .filter_map(|s| {
                    let cover = (b.min(s as f64 + 1.0) - a.max(s as f64)) / scale;
                    (cover > 0.0).then_some((s, cover as f32))
                })
                .collect()
        })
        .collect()
}

/// Reduces a square master image (premultiplied linear light, so dithered colours average
/// the way the eye mixes them) to `to` pixels.
fn reduce(img: &[Px], to: usize) -> Vec<Px> {
    if to == MASTER {
        return img.to_vec();
    }
    let ws = weights(MASTER, to);
    let mut rows = vec![[0.0; 4]; to * MASTER];
    for y in 0..MASTER {
        for (ox, w) in ws.iter().enumerate() {
            let mut s = [0.0; 4];
            for &(sx, f) in w {
                let p = img[y * MASTER + sx];
                for k in 0..4 {
                    s[k] += p[k] * f;
                }
            }
            rows[y * to + ox] = s;
        }
    }
    let mut out = vec![[0.0; 4]; to * to];
    for (oy, w) in ws.iter().enumerate() {
        for x in 0..to {
            let mut s = [0.0; 4];
            for &(sy, f) in w {
                let p = rows[sy * to + x];
                for k in 0..4 {
                    s[k] += p[k] * f;
                }
            }
            out[oy * to + x] = s;
        }
    }
    out
}

fn to_rgba8(img: &[Px]) -> Vec<u8> {
    img.iter()
        .flat_map(|p| {
            let a = p[3].clamp(0.0, 1.0);
            if a <= 0.0 {
                return [0; 4];
            }
            let c = |v: f32| (linear_to_srgb((v / a).clamp(0.0, 1.0)) * 255.0).round() as u8;
            [c(p[0]), c(p[1]), c(p[2]), (a * 255.0).round() as u8]
        })
        .collect()
}

fn png_bytes(img: &[Px], size: usize) -> Vec<u8> {
    let rgba = to_rgba8(&reduce(img, size));
    let mut out = Vec::new();
    let mut enc = png::Encoder::new(&mut out, size as u32, size as u32);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    enc.set_compression(png::Compression::High);
    enc.set_source_srgb(png::SrgbRenderingIntent::Perceptual);
    let mut writer = enc.write_header().expect("PNG header");
    writer.write_image_data(&rgba).expect("PNG data");
    writer.finish().expect("PNG end");
    out
}

/// A Windows `.ico` holding one PNG per size (supported since Windows Vista).
fn ico_bytes(images: &[(usize, Vec<u8>)]) -> Vec<u8> {
    let mut out = Vec::new();
    for v in [0u16, 1, images.len() as u16] {
        out.extend(v.to_le_bytes());
    }
    let mut offset = 6 + 16 * images.len();
    for (size, png) in images {
        let dim = if *size >= 256 { 0 } else { *size as u8 }; // 0 means 256
        out.extend([dim, dim, 0, 0]);
        out.extend(1u16.to_le_bytes()); // colour planes
        out.extend(32u16.to_le_bytes()); // bits per pixel
        out.extend((png.len() as u32).to_le_bytes());
        out.extend((offset as u32).to_le_bytes());
        offset += png.len();
    }
    for (_, png) in images {
        out.extend(png);
    }
    out
}

fn write(path: &Path, bytes: &[u8]) {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).unwrap_or_else(|e| panic!("{}: {e}", dir.display()));
    }
    std::fs::write(path, bytes).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    println!("{:>8} bytes  {}", bytes.len(), path.display());
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [root, iconset] = args.as_slice() else {
        eprintln!("usage: icon-gen <repo-root> <iconset-dir>");
        std::process::exit(2);
    };
    let (root, iconset) = (Path::new(root), Path::new(iconset));
    let pal = Palettes::new();
    let plain = Icon { margin: 32.0, shadow: false }.render(&pal);
    let mac = Icon { margin: 100.0, shadow: true }.render(&pal);

    let icon_dir = root.join("packaging/icon");
    for size in [1024, 512, 256, 128, 64, 32, 16] {
        write(&icon_dir.join(format!("icon_{size}.png")), &png_bytes(&plain, size));
    }
    for size in [1024, 256] {
        write(&icon_dir.join(format!("icon_macos_{size}.png")), &png_bytes(&mac, size));
    }
    let ico: Vec<(usize, Vec<u8>)> = [16, 24, 32, 48, 64, 128, 256].map(|s| (s, png_bytes(&plain, s))).into();
    write(&root.join("packaging/windows/dithergl.ico"), &ico_bytes(&ico));
    write(&root.join("web/favicon.png"), &png_bytes(&plain, 64));
    // iOS rounds the corners itself and shows transparency as black: a tile without a border on
    // an opaque background of its darkest colour.
    let [r, g, b] = lin(TILE[0]);
    let full = Icon { margin: 0.0, shadow: false }.render(&pal);
    let opaque: Vec<Px> = full.into_iter().map(|p| over([r, g, b, 1.0], p)).collect();
    for size in [180, 512] {
        write(&root.join(format!("web/icon-{size}.png")), &png_bytes(&opaque, size));
    }
    write(&root.join("ios/App/Assets.xcassets/AppIcon.appiconset/icon.png"), &png_bytes(&opaque, 1024));
    for (pt, scale) in [16, 32, 128, 256, 512].into_iter().flat_map(|pt| [(pt, 1), (pt, 2)]) {
        let suffix = if scale == 2 { "@2x" } else { "" };
        write(&iconset.join(format!("icon_{pt}x{pt}{suffix}.png")), &png_bytes(&mac, pt * scale));
    }
}
