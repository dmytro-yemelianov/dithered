//! Per-frame parameters of the dither pass (port of `RenderState` in `rendering/states.py`).

use serde::{Deserialize, Serialize};

/// Names of the dither modes, indexed by `u_dither_mode`. Indices 0-9 are the Python app's
/// modes (`manager_state.DitherState`) and keep their numbers, which presets use. Its
/// "Floyd-Steinberg", "Atkinson" and "Burkes" are per-pixel noise thresholds, so they are
/// labelled "(noise)"; the real error-diffusion algorithms follow from
/// [`diffusion::FIRST_MODE`](crate::diffusion::FIRST_MODE), in the order of
/// [`diffusion::KERNELS`](crate::diffusion::KERNELS).
pub const DITHER_MODES: [&str; 17] = [
    "Floyd-Steinberg (noise)",
    "Bayer 4x4",
    "Bayer 8x8",
    "Blue Noise",
    "Halftone",
    "Random",
    "Atkinson (noise)",
    "Burkes (noise)",
    "Pattern-based",
    "None",
    "Floyd-Steinberg (error diffusion)",
    "Atkinson (error diffusion)",
    "Burkes (error diffusion)",
    "Sierra (error diffusion)",
    "Sierra Lite (error diffusion)",
    "Stucki (error diffusion)",
    "Jarvis-Judice-Ninke (error diffusion)",
];

/// Main-pass uniforms that change with user input.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct RenderParams {
    pub dither_mode: i32,
    pub pattern_id: i32,
    pub zoom: f32,
    pub pan: [f32; 2],
    /// Width / height of the source image.
    pub image_aspect: f32,
    pub show_quote: bool,
    /// Error-diffusion modes: serpentine scan and the share of the error passed on (0..1).
    #[serde(default = "yes")]
    pub serpentine: bool,
    #[serde(default = "one")]
    pub diffusion_strength: f32,
}

fn yes() -> bool {
    true
}

fn one() -> f32 {
    1.0
}

impl RenderParams {
    /// The error-diffusion kernel of the current mode (`None` for the shader's own modes).
    pub fn diffusion_kernel(&self) -> Option<&'static crate::diffusion::Kernel> {
        crate::diffusion::kernel_for_mode(self.dither_mode)
    }

    pub fn diffusion_options(&self) -> crate::diffusion::Options {
        crate::diffusion::Options { serpentine: self.serpentine, strength: self.diffusion_strength }
    }
}

impl Default for RenderParams {
    fn default() -> Self {
        Self {
            dither_mode: 0,
            pattern_id: 0,
            zoom: 1.0,
            pan: [0.0, 0.0],
            image_aspect: 1.0,
            show_quote: true,
            serpentine: true,
            diffusion_strength: 1.0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::diffusion::{FIRST_MODE, KERNELS};

    #[test]
    fn error_diffusion_modes_follow_the_python_ones() {
        assert_eq!(DITHER_MODES[9], "None");
        assert_eq!(DITHER_MODES.len(), FIRST_MODE as usize + KERNELS.len());
        for (i, k) in KERNELS.iter().enumerate() {
            let name = DITHER_MODES[FIRST_MODE as usize + i];
            assert_eq!(name, format!("{} (error diffusion)", k.name));
            let p = RenderParams { dither_mode: FIRST_MODE + i as i32, ..Default::default() };
            assert_eq!(p.diffusion_kernel().map(|k| k.name), Some(k.name));
        }
        for mode in 0..FIRST_MODE {
            assert!(RenderParams { dither_mode: mode, ..Default::default() }.diffusion_kernel().is_none());
        }
    }
}
