//! ditherGL application: kernel services, the display host and the UI.

#[cfg(not(target_arch = "wasm32"))]
pub mod api;
pub mod base64;
pub mod capture;
pub mod config;
pub mod dropped;
pub mod host;
pub mod input;
pub mod keymap;
pub mod script;
pub mod services;
pub mod store;
pub mod ui;
#[cfg(target_arch = "wasm32")]
pub mod web;

use std::sync::Arc;

/// Process start, for the startup measurement printed with `DITHERGL_BENCH`.
#[cfg(not(target_arch = "wasm32"))]
pub static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();

use dither_kernel::Kernel;

use crate::services::overlays::{MenuService, QuoteService};
use crate::services::{
    assets::AssetService, palette::PaletteService, presets::PresetService, state::StateService, system::SystemService,
};
use crate::services::{
    audio::AudioService,
    recorder::{RecorderService, RecordingSettings},
    video::VideoService,
};
use crate::store::AssetStore;

/// Builds the kernel with every service registered (supervised where a fresh instance is a
/// sensible recovery).
pub fn build_kernel(cfg: &config::Config, store: Arc<dyn AssetStore>) -> Kernel {
    let mut k = Kernel::new();
    let view = cfg.initial_view();
    k.register(StateService::new(view))
        .register_supervised(PaletteService::default)
        .register(AssetService::new(store, Some(cfg.default_image.clone())))
        .register(PresetService::default())
        .register_supervised(QuoteService::default)
        .register_supervised(MenuService::default)
        .register(VideoService::new())
        .register(RecorderService::new(RecordingSettings {
            output_dir: cfg.recordings_dir.clone(),
            ..Default::default()
        }))
        .register(AudioService::new())
        .register(services::keymap::KeymapService::new(cfg))
        .register(SystemService::default());
    k
}
