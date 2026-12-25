//! Help > About (a no-op in Python).

use eframe::egui;

use super::Cx;

pub fn window(ctx: &egui::Context, cx: &mut Cx) {
    if !cx.st.show_about {
        return;
    }
    let mut open = true;
    egui::Window::new("About")
        .open(&mut open)
        .collapsible(false)
        .resizable(false)
        .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
        .show(ctx, |ui| {
            ui.heading(format!("ditherGL {}", env!("CARGO_PKG_VERSION")));
            ui.label("Retro dithering with CRT and VHS screen effects.");
            ui.separator();
            ui.label("F1 hides the interface. Help > Keyboard Shortcuts lists every hotkey.");
            ui.label("Scripts and agents can drive the app through the control API (docs/api.md).");
        });
    if !open {
        cx.st.show_about = false;
    }
}
