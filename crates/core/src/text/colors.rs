//! 8-bit overlay colours derived from the active palette (port of the colour setup at the top of
//! `create_text_texture` / `create_menu_texture` in `utils/font.py`).
//!
//! Python computes `palettes[palette_mode] * 255` in float32 and writes each channel with `int()`,
//! which truncates: pink 4-bit gives 127.5 → 127. Every palette lookup clamps the index to
//! `[0, len - 1]`, which matters for adaptive palettes with fewer than 16 colours.

use crate::palettes::{Rgb, Selection, ADAPTIVE};

/// The palette as the text overlays see it: one `[r, g, b]` byte triple per palette entry.
///
/// Never empty. Lookups clamp out-of-range indices to the nearest valid entry, exactly like the
/// Python `max(0, min(len(P) - 1, idx))` pattern.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OverlayColors {
    colors: Vec<[u8; 3]>,
}

impl OverlayColors {
    /// Converts float palette entries with `trunc(c_f32 * 255)` (saturating outside 0..=1).
    ///
    /// Pass the palette exactly as the overlays should see it: for Famous and Color-grade modes
    /// that is the 16 uploaded colours, for Adaptive mode the k-colour result (any length). An
    /// empty slice gives a single black entry (Python's not-yet-calculated adaptive placeholder
    /// is all black too).
    pub fn new(colors: &[Rgb]) -> Self {
        let colors: Vec<[u8; 3]> = colors.iter().map(|c| c.map(|v| (v * 255.0f32) as u8)).collect();
        Self::from_u8(colors)
    }

    /// Uses already-converted 8-bit colours (for example `GradePalette::overlay_u8`).
    pub fn from_u8(mut colors: Vec<[u8; 3]>) -> Self {
        if colors.is_empty() {
            colors.push([0, 0, 0]);
        }
        Self { colors }
    }

    /// Overlay colours for a palette selection. `adaptive` is the current k-means palette, used
    /// only when the selection is in Adaptive mode (Python's `palettes[2]`, not padded to 16).
    pub fn from_selection(selection: &Selection, adaptive: &[Rgb]) -> Self {
        if selection.mode == ADAPTIVE {
            Self::new(adaptive)
        } else {
            Self::new(&selection.colors(adaptive))
        }
    }

    /// Number of palette entries (at least 1).
    pub fn len(&self) -> usize {
        self.colors.len()
    }

    /// Always false: there is at least one entry. Present for API symmetry with `len`.
    pub fn is_empty(&self) -> bool {
        false
    }

    /// Entry `idx`, clamped to `[0, len - 1]`.
    pub fn get(&self, idx: i64) -> [u8; 3] {
        let last = self.colors.len() as i64 - 1;
        self.colors[idx.clamp(0, last) as usize]
    }

    /// Clamps a palette index to `[0, len - 1]`.
    pub fn clamp_index(&self, idx: i64) -> i64 {
        idx.clamp(0, self.colors.len() as i64 - 1)
    }

    /// Quote box background: palette index 0.
    pub fn background(&self) -> [u8; 3] {
        self.get(0)
    }

    /// Menu text colour: palette index 15 (the last entry for shorter palettes).
    pub fn text(&self) -> [u8; 3] {
        self.get(15)
    }

    /// Menu highlight colour for the selected item and arrows: palette index 14 (or the last).
    pub fn highlight(&self) -> [u8; 3] {
        self.get(14)
    }

    /// All entries.
    pub fn as_slice(&self) -> &[[u8; 3]] {
        &self.colors
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::palettes;

    #[test]
    fn truncates_like_python() {
        let c = OverlayColors::new(&[[0.5, 0.1, 1.0]]);
        // 0.5*255 = 127.5 -> 127; f32(0.1)*255 = 25.5000004 -> 25
        assert_eq!(c.get(0), [127, 25, 255]);
    }

    #[test]
    fn matches_exported_overlay_u8() {
        for b in palettes::grade_bases() {
            for &bits in palettes::bitness_values() {
                let g = palettes::grade(&b.name, bits).unwrap();
                if g.overlay_u8.is_empty() {
                    continue;
                }
                assert_eq!(OverlayColors::new(&g.colors).as_slice(), &g.overlay_u8[..], "{}/{bits}", b.name);
            }
        }
    }

    #[test]
    fn clamps_indices() {
        let c = OverlayColors::new(&[[0.0; 3], [1.0; 3]]);
        assert_eq!(c.get(-3), [0, 0, 0]);
        assert_eq!(c.get(15), [255, 255, 255]);
        assert_eq!(c.text(), [255, 255, 255]);
        assert_eq!(OverlayColors::new(&[]).len(), 1);
    }

    #[test]
    fn selection_uses_raw_adaptive_palette() {
        let sel = Selection { mode: ADAPTIVE, ..Selection::default() };
        let c = OverlayColors::from_selection(&sel, &[[0.0; 3], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]]);
        assert_eq!(c.len(), 3);
        assert_eq!(c.text(), [0, 255, 0]);
        let famous = Selection { mode: palettes::FAMOUS, ..Selection::default() };
        assert_eq!(OverlayColors::from_selection(&famous, &[]).get(1), [255, 255, 255]);
    }
}
