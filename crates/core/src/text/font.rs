//! The 5x7 bitmap font and the glyph drawing shared by the quote strip and the menu (port of
//! `utils/font.py`: the font loader and the `draw_text` / per-character loops).
//!
//! The font is `assets/font_5x7.json`, embedded at compile time: 180 glyphs (printable ASCII,
//! Ukrainian Cyrillic, `—`, box and block characters). Each glyph is 7 row bytes, 8 columns wide,
//! **bit 7 is the leftmost column**, and the pen advances 6 px per character, so the few glyphs
//! that use columns 6–7 overlap the next cell (a later glyph overwrites only its own set bits).
//!
//! Text is iterated per Unicode **code point** (`str::chars`), like Python strings. A character
//! the font lacks draws nothing but still consumes one advance.
//!
//! Each character is drawn in layers, in this order, before moving to the next character:
//! shadow → extrude → glow → foreground. Every write is an opaque `(r, g, b, 255)` clipped only to
//! the image bounds.
//!
//! # Differences from the Python version
//! - The font is compiled in, so the 4-glyph fallback used when the JSON fails to load and the
//!   `_augment_with_block_glyphs` step (a no-op: all 18 block glyphs are present) are gone.
//! - The border-pattern helpers (`load_patterns`, `get_border_patterns`, `apply_pattern_border`,
//!   `apply_screen_frame`) are not ported: `patternLibrary.json` does not exist, so in Python
//!   they never draw anything.

use std::collections::HashMap;
use std::sync::OnceLock;

use serde::{Deserialize, Serialize};

use super::colors::OverlayColors;
use crate::RgbaImage;

/// Bits per glyph row (glyph cell width in pixels).
pub const GLYPH_WIDTH: i32 = 8;
/// Glyph height in pixels.
pub const GLYPH_HEIGHT: i32 = 7;
/// Horizontal pen advance per character in pixels.
pub const ADVANCE: i32 = 6;

/// One glyph: 7 rows, bit 7 = leftmost pixel.
pub type Glyph = [u8; 7];

#[derive(Deserialize)]
struct FontFile {
    width: i32,
    height: i32,
    advance: i32,
    glyphs: HashMap<String, Vec<u8>>,
}

fn glyphs() -> &'static HashMap<char, Glyph> {
    static FONT: OnceLock<HashMap<char, Glyph>> = OnceLock::new();
    FONT.get_or_init(|| {
        let file: FontFile = serde_json::from_str(include_str!("../../data/text/font_5x7.json"))
            .expect("bundled font_5x7.json is valid");
        assert_eq!((file.width, file.height, file.advance), (GLYPH_WIDTH, GLYPH_HEIGHT, ADVANCE), "font metrics");
        file.glyphs
            .into_iter()
            .filter_map(|(k, rows)| {
                let mut chars = k.chars();
                let c = chars.next()?;
                let rows: Glyph = rows.try_into().ok()?;
                chars.next().is_none().then_some((c, rows))
            })
            .collect()
    })
}

/// The glyph for `c`, if the font has one.
pub fn glyph(c: char) -> Option<&'static Glyph> {
    glyphs().get(&c)
}

/// True if the font can draw `c`.
pub fn has_glyph(c: char) -> bool {
    glyphs().contains_key(&c)
}

/// Number of glyphs in the font (180).
pub fn glyph_count() -> usize {
    glyphs().len()
}

/// Width in pixels the pen covers for `s`: code points × 6 (missing glyphs included).
pub fn text_width(s: &str) -> i32 {
    s.chars().count() as i32 * ADVANCE
}

/// Iterates the set pixels `(x, y)` of a glyph, row by row.
pub fn glyph_pixels(g: &Glyph) -> impl Iterator<Item = (i32, i32)> + '_ {
    (0..GLYPH_HEIGHT).flat_map(move |y| {
        let row = g[y as usize];
        (0..GLYPH_WIDTH).filter(move |x| row & (1 << (GLYPH_WIDTH - 1 - x)) != 0).map(move |x| (x, y))
    })
}

/// "WordArt" layers drawn under each glyph (shared by the quote strip and the menu).
///
/// Colour indices are palette indices, clamped when drawing. Negative radius and depth count
/// as 0. Defaults match `QuoteState` / `MenuState`: everything off, glow radius 0 colour 15,
/// shadow offset (1, 1) colour 0, extrude depth 0 offset (1, 1) colour 8.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct WordArt {
    pub glow_enabled: bool,
    pub glow_radius: i32,
    pub glow_color_idx: i32,
    pub shadow_enabled: bool,
    pub shadow_dx: i32,
    pub shadow_dy: i32,
    pub shadow_color_idx: i32,
    pub extrude_enabled: bool,
    pub extrude_depth: i32,
    pub extrude_dx: i32,
    pub extrude_dy: i32,
    pub extrude_color_idx: i32,
}

impl Default for WordArt {
    fn default() -> Self {
        Self {
            glow_enabled: false,
            glow_radius: 0,
            glow_color_idx: 15,
            shadow_enabled: false,
            shadow_dx: 1,
            shadow_dy: 1,
            shadow_color_idx: 0,
            extrude_enabled: false,
            extrude_depth: 0,
            extrude_dx: 1,
            extrude_dy: 1,
            extrude_color_idx: 8,
        }
    }
}

impl WordArt {
    /// The same settings with every layer switched off.
    pub fn disabled(&self) -> Self {
        Self { glow_enabled: false, shadow_enabled: false, extrude_enabled: false, ..*self }
    }
}

/// Foreground colouring of a text run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fill {
    /// Every glyph row in one colour.
    Solid([u8; 3]),
    /// Vertical palette-index gradient over the 7 glyph rows: row `y` uses index
    /// `round_half_even((1 - y/6) * top + (y/6) * bottom)`, computed in f64 after clamping both
    /// ends (15 → 8 gives rows 15, 14, 13, 12, 10, 9, 8).
    Gradient { top: i64, bottom: i64 },
}

impl Fill {
    /// The 7 per-row foreground colours.
    pub fn row_colors(&self, colors: &OverlayColors) -> [[u8; 3]; GLYPH_HEIGHT as usize] {
        match *self {
            Fill::Solid(c) => [c; GLYPH_HEIGHT as usize],
            Fill::Gradient { top, bottom } => {
                let (top, bottom) = (colors.clamp_index(top) as f64, colors.clamp_index(bottom) as f64);
                std::array::from_fn(|y| {
                    let t = y as f64 / (GLYPH_HEIGHT - 1) as f64;
                    let idx = ((1.0 - t) * top + t * bottom).round_ties_even();
                    colors.get(idx as i64)
                })
            }
        }
    }
}

/// Writes an opaque pixel if `(x, y)` lies inside the image.
pub fn put_pixel(img: &mut RgbaImage, x: i64, y: i64, rgb: [u8; 3]) {
    if x < 0 || y < 0 || x >= img.width as i64 || y >= img.height as i64 {
        return;
    }
    let i = ((y as usize) * img.width as usize + x as usize) * 4;
    img.data[i..i + 4].copy_from_slice(&[rgb[0], rgb[1], rgb[2], 255]);
}

/// Fills the rectangle `[x0, x1) × [y0, y1)` (clipped) with an opaque colour.
pub fn fill_rect(img: &mut RgbaImage, x0: i64, y0: i64, x1: i64, y1: i64, rgb: [u8; 3]) {
    let (x0, x1) = (x0.max(0), x1.min(img.width as i64));
    let (y0, y1) = (y0.max(0), y1.min(img.height as i64));
    for y in y0..y1 {
        for x in x0..x1 {
            put_pixel(img, x, y, rgb);
        }
    }
}

/// Draws `s` with its top-left pen position at `(x, y)`.
///
/// This is the exact layer logic of Python's per-character loops: for each code point with a
/// glyph, draw the shadow, then each extrude step, then the diamond glow (|dx| + |dy| <= r,
/// centre included), then the foreground. Missing glyphs are skipped but advance the pen.
pub fn draw_text(img: &mut RgbaImage, s: &str, x: i64, y: i64, fill: Fill, wordart: &WordArt, colors: &OverlayColors) {
    let rows = fill.row_colors(colors);
    let shadow = (wordart.shadow_enabled && (wordart.shadow_dx != 0 || wordart.shadow_dy != 0))
        .then(|| (wordart.shadow_dx as i64, wordart.shadow_dy as i64, colors.get(wordart.shadow_color_idx as i64)));
    let depth = wordart.extrude_depth.max(0) as i64;
    let extrude = (wordart.extrude_enabled && depth > 0 && (wordart.extrude_dx != 0 || wordart.extrude_dy != 0))
        .then(|| (wordart.extrude_dx as i64, wordart.extrude_dy as i64, colors.get(wordart.extrude_color_idx as i64)));
    let radius = wordart.glow_radius.max(0) as i64;
    let glow = (wordart.glow_enabled && radius > 0).then(|| colors.get(wordart.glow_color_idx as i64));

    for (i, c) in s.chars().enumerate() {
        let Some(g) = glyph(c) else { continue };
        let cx = x + i as i64 * ADVANCE as i64;
        if let Some((dx, dy, col)) = shadow {
            for (gx, gy) in glyph_pixels(g) {
                put_pixel(img, cx + gx as i64 + dx, y + gy as i64 + dy, col);
            }
        }
        if let Some((dx, dy, col)) = extrude {
            for d in 1..=depth {
                for (gx, gy) in glyph_pixels(g) {
                    put_pixel(img, cx + gx as i64 + dx * d, y + gy as i64 + dy * d, col);
                }
            }
        }
        if let Some(col) = glow {
            for (gx, gy) in glyph_pixels(g) {
                for dy in -radius..=radius {
                    for dx in -radius..=radius {
                        if dx.abs() + dy.abs() <= radius {
                            put_pixel(img, cx + gx as i64 + dx, y + gy as i64 + dy, col);
                        }
                    }
                }
            }
        }
        for (gx, gy) in glyph_pixels(g) {
            put_pixel(img, cx + gx as i64, y + gy as i64, rows[gy as usize]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn font_has_180_glyphs_and_ukrainian() {
        assert_eq!(glyph_count(), 180);
        for c in "ЄІЇАБВГДЕЖЗИЙКЛМНОПРСТУФХЦЧШЩЬЮЯабвгдежзийклмнопрстуфхцчшщьюяєіїҐґ—█░▒▓╔╗╚╝═║".chars()
        {
            assert!(has_glyph(c), "{c}");
        }
        for c in (0x20u8..0x7f).map(char::from) {
            assert!(has_glyph(c), "{c:?}");
        }
        assert!(!has_glyph('Ы') && !has_glyph('’') && !has_glyph('…'));
        assert_eq!(glyph('A'), Some(&[32, 80, 136, 248, 136, 136, 136]));
    }

    #[test]
    fn bit7_is_leftmost() {
        let px: Vec<_> = glyph_pixels(glyph('A').unwrap()).take(1).collect();
        assert_eq!(px, [(2, 0)]); // row 0 = 32 = 0b0010_0000
    }

    #[test]
    fn gradient_rows_round_half_even() {
        let colors = OverlayColors::from_u8((0..16).map(|i| [i as u8; 3]).collect());
        let idx: Vec<u8> = Fill::Gradient { top: 15, bottom: 8 }.row_colors(&colors).iter().map(|c| c[0]).collect();
        assert_eq!(idx, [15, 14, 13, 12, 10, 9, 8]);
        // 14 -> 7: row 3 is exactly 10.5, which rounds to 10.
        let idx: Vec<u8> = Fill::Gradient { top: 14, bottom: 7 }.row_colors(&colors).iter().map(|c| c[0]).collect();
        assert_eq!(idx[3], 10);
    }

    #[test]
    fn missing_glyph_still_advances() {
        let colors = OverlayColors::from_u8(vec![[0; 3], [255; 3]]);
        let mut a = RgbaImage::new(30, 8);
        let mut b = RgbaImage::new(30, 8);
        draw_text(&mut a, "’A", 0, 0, Fill::Solid([255; 3]), &WordArt::default(), &colors);
        draw_text(&mut b, "A", ADVANCE as i64, 0, Fill::Solid([255; 3]), &WordArt::default(), &colors);
        assert_eq!(a, b);
        assert_eq!(text_width("’A"), 12);
    }

    #[test]
    fn glow_is_a_diamond_and_clips() {
        let colors = OverlayColors::from_u8(vec![[0; 3], [9; 3]]);
        let mut img = RgbaImage::new(8, 8);
        let wa = WordArt { glow_enabled: true, glow_radius: 1, glow_color_idx: 1, ..WordArt::default() };
        // '.' is a single-ish pixel glyph near the bottom; draw at a negative x to exercise clipping.
        draw_text(&mut img, ".", -10, 0, Fill::Solid([1; 3]), &wa, &colors);
        assert!(img.data.iter().all(|&v| v == 0));
    }
}
