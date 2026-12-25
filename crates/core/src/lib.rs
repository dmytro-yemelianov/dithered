//! ditherGL domain logic. Pure Rust with no GL, windowing or file I/O, so it builds for every
//! target (native and wasm32) and is unit-tested without a GPU.

pub mod diffusion;
pub mod effects;
pub mod palettes;
pub mod presets;
pub mod render_state;
pub mod rng;
pub mod text;

pub use effects::EffectsState;
pub use render_state::{RenderParams, DITHER_MODES};

/// An RGBA8 image, rows top first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RgbaImage {
    pub width: u32,
    pub height: u32,
    pub data: Vec<u8>,
}

impl RgbaImage {
    pub fn new(width: u32, height: u32) -> Self {
        Self { width, height, data: vec![0; (width * height * 4) as usize] }
    }
}
