//! Kernel services. Each owns its state; others reach it through commands and events.

pub mod assets;
pub mod audio;
pub mod keymap;
pub mod overlays;
pub mod palette;
pub mod presets;
pub mod recorder;
pub mod state;
pub mod system;
pub mod video;
