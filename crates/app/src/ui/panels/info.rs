//! "Info" (Python `_render_info_panel`): a summary of the current state. Python printed the
//! dither mode's index; this prints its name.

use dither_core::DITHER_MODES;
use eframe::egui;

use super::Cx;
use crate::ui::data::{f64_of, i64_of, str_of};

pub fn ui(ui: &mut egui::Ui, cx: &mut Cx) {
    let snap = cx.snap;
    let v = &snap.view;
    ui.label("ditherGL");
    ui.separator();
    ui.label(format!("Resolution: {}x{}", v.pixel_width, v.pixel_height));
    ui.label(format!("Scale: {}x", v.scale));
    ui.label(format!("Preset: {}", str_of(&snap.state, &["preset", "current_preset"]).unwrap_or_default()));
    let mode = v.dither_mode.clamp(0, DITHER_MODES.len() as i32 - 1) as usize;
    ui.label(format!("Dither: {}", DITHER_MODES[mode]));
    ui.label(format!("Palette: {}", snap.palette.selection.label()));
    ui.label(format!("Zoom: {:.2}x", v.target_zoom));
    if let Some(name) = super::assets::current_name(snap) {
        ui.label(format!("Source: {name}"));
    }
    if let Some(status) = snap.recording_status().filter(|s| s != "stopped") {
        ui.separator();
        ui.label(format!("Recording: {}", status.to_uppercase()));
        if status == "recording" || status == "paused" {
            ui.label(format!("Duration: {:.1}s", f64_of(&snap.recording, &["duration"], 0.0)));
            ui.label(format!("Frames: {}", i64_of(&snap.recording, &["frame_count", "frames"], 0)));
        }
    }
}
