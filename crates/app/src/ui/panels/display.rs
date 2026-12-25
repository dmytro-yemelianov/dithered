//! "Display" (Python `DisplayPanel`): quotes toggle, easing, canvas size and scale, and
//! resolution presets. The size sliders commit when released, so dragging them does not
//! resize the window and the canvas on every tick as in Python. "Pixel-Perfect Mode" and
//! "Pixel Aspect Ratio" had no effect in Python and are not ported.

use dither_kernel::json;
use eframe::egui;

use super::Cx;
use crate::ui::data::find;
use crate::ui::widgets::slider_on_release;

/// A resolution button: label, width, height.
type Resolution = (&'static str, u32, u32);

/// Resolution presets, two per row, by section (Python labels).
pub const RESOLUTIONS: [(&str, &[Resolution]); 5] = [
    (
        "Console Presets:",
        &[
            ("NES (256x240)", 256, 240),
            ("Game Boy (160x144)", 160, 144),
            ("SNES (256x224)", 256, 224),
            ("Genesis (320x224)", 320, 224),
        ],
    ),
    (
        "Computer Systems:",
        &[
            ("ZX Spectrum (192x256)", 192, 256),
            ("C64 (320x200)", 320, 200),
            ("Apple II (280x192)", 280, 192),
            ("Atari ST (320x200)", 320, 200),
        ],
    ),
    ("Modern Pixel Art:", &[("Pico-8 (128x128)", 128, 128), ("TIC-80 (240x136)", 240, 136)]),
    ("Arcade Games:", &[("Tetris (10x20 cells → 320x640)", 320, 640), ("Pac-Man (224x288)", 224, 288)]),
    (
        "Computer Portrait Presets:",
        &[
            ("ZX Spectrum Portrait (192x256)", 192, 256),
            ("C64 Portrait (200x320)", 200, 320),
            ("Apple II Portrait (192x280)", 192, 280),
            ("Atari ST Portrait (200x320)", 200, 320),
        ],
    ),
];

pub fn ui(ui: &mut egui::Ui, cx: &mut Cx) {
    let view = cx.snap.view.clone();

    // Python read a key that never existed, so this checkbox could only turn quotes off.
    let mut quotes = view.show_quote;
    if ui.checkbox(&mut quotes, "Show Quotes").changed() {
        cx.send("set_show_quote", json!({"visible": quotes}));
    }
    let mut easing = view.easing_speed;
    if ui.add(egui::Slider::new(&mut easing, 1.0..=20.0).fixed_decimals(3).text("Easing Speed")).changed() {
        cx.send("set_easing", json!({"speed": easing}));
    }

    ui.separator();
    ui.label("Screen Dimensions:");
    ui.label(format!("Pixels: {} x {}", view.pixel_width, view.pixel_height));
    if let Some([w, h]) =
        find(&cx.snap.state, &["window_size"]).and_then(|v| serde_json::from_value::<[u32; 2]>(v.clone()).ok())
    {
        ui.label(format!("Window: {w} x {h}"));
    }
    ui.label(format!("Screen Aspect Ratio: {:.3}:1", view.pixel_width as f32 / view.pixel_height.max(1) as f32));

    let drag = &mut cx.st.drag;
    if let Some(s) = slider_on_release(ui, drag, "pixel_scale", view.scale as f64, 1.0..=8.0, "Pixel Scale") {
        cx.acts.send("set_scale", json!({"scale": s as u32}));
    }
    if let Some(w) = slider_on_release(ui, drag, "pixel_width", view.pixel_width as f64, 64.0..=1920.0, "Pixel Width") {
        cx.acts.send("set_pixel_size", json!({"width": w as u32, "height": view.pixel_height}));
    }
    if let Some(h) =
        slider_on_release(ui, drag, "pixel_height", view.pixel_height as f64, 48.0..=1080.0, "Pixel Height")
    {
        cx.acts.send("set_pixel_size", json!({"width": view.pixel_width, "height": h as u32}));
    }

    for (i, (section, items)) in RESOLUTIONS.iter().enumerate() {
        if i == RESOLUTIONS.len() - 1 {
            ui.separator();
        }
        ui.label(*section);
        for pair in items.chunks(2) {
            ui.horizontal(|ui| {
                for (label, w, h) in pair {
                    let current = (view.pixel_width, view.pixel_height) == (*w, *h);
                    if ui.add(egui::Button::selectable(current, *label)).clicked() {
                        cx.send("set_pixel_size", json!({"width": w, "height": h}));
                    }
                }
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::state::{MAX_PIXELS, MIN_PIXELS};

    #[test]
    fn resolution_presets_are_valid_sizes() {
        let n: usize = RESOLUTIONS.iter().map(|(_, r)| r.len()).sum();
        assert_eq!(n, 16);
        for (_, items) in RESOLUTIONS {
            for (label, w, h) in items {
                assert!((MIN_PIXELS..=MAX_PIXELS).contains(w) && (MIN_PIXELS..=MAX_PIXELS).contains(h), "{label}");
                assert!(label.contains(&format!("{w}x{h}")), "{label}");
            }
        }
    }
}
