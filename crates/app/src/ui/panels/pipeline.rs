//! "Pipeline Order" (Python `PipelinePanel`): a read-only outline of the render passes.

use eframe::egui;

use super::Cx;

pub const STAGES: [(&str, &[&str]); 5] = [
    ("Main Pass", &["Sample image texture", "Dithering / Palette mapping (fragment)"]),
    ("Quote Overlay", &["Render quote texture (bottom strip)"]),
    ("Menu Overlay", &["Render centered menu texture (optional)"]),
    (
        "Effects Pass (Screen Shader)",
        &[
            "Pillow distortion",
            "VHS tracking",
            "Wiggling",
            "Pixel separation / Matrix modes",
            "Color bleeding",
            "After-glow mix",
            "Frame ghosting mix",
            "Noise",
            "Rolling bars",
            "RF interference",
            "Dropout lines",
            "Interlacing",
            "Bloom / Glow",
            "Screen burn-in",
        ],
    ),
    ("Upscale", &["Blit pixel buffer to window size with effects"]),
];

pub fn ui(ui: &mut egui::Ui, _cx: &mut Cx) {
    ui.label("Rendering Pipeline Order");
    ui.separator();
    for (stage, steps) in STAGES {
        ui.collapsing(stage, |ui| {
            for s in steps {
                ui.label(format!("• {s}"));
            }
        });
    }
}
