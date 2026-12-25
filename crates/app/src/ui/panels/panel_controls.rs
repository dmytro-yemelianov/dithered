//! "Panel Controls": the column of panel toggle buttons (Python `WindowManagerPanel`).

use eframe::egui::{self, Color32};

use super::{Cx, Panel};

const GROUPS: [(&str, &[(&str, Panel)]); 4] = [
    (
        "Core",
        &[
            ("Display", Panel::Display),
            ("Assets", Panel::Assets),
            ("Presets", Panel::Presets),
            ("Palette", Panel::Palette),
        ],
    ),
    ("Effects", &[("Effects", Panel::Effects), ("Pipeline", Panel::Pipeline)]),
    ("Tools", &[("Recording", Panel::Recording), ("Settings", Panel::Settings), ("Menu", Panel::Menu)]),
    ("Info", &[("Info", Panel::Info), ("Quotes", Panel::Quotes), ("Video", Panel::VideoControls)]),
];

const ON: Color32 = Color32::from_rgb(51, 153, 51);
const OFF: Color32 = Color32::from_rgb(102, 102, 102);

pub fn window(ctx: &egui::Context, cx: &mut Cx) {
    if !cx.st.is_open(Panel::PanelControls) {
        return;
    }
    let (pos, size) = Panel::PanelControls.default_rect(ctx.content_rect());
    let mut open = true;
    egui::Window::new(Panel::PanelControls.title())
        .open(&mut open)
        .fixed_pos(pos)
        .auto_sized()
        .collapsible(false)
        .frame(super::panel_frame(ctx, crate::ui::PANEL_FILL))
        .show(ctx, |ui| {
            // Fits its content; scrolls only when the window is too short for it.
            ui.set_width(size[0]);
            egui::ScrollArea::vertical().max_height(size[1]).show(ui, |ui| body(ui, cx));
        });
    if !open {
        cx.st.set_open(Panel::PanelControls, false);
    }
}

pub fn body(ui: &mut egui::Ui, cx: &mut Cx) {
    let w = ui.available_width();
    let button = |ui: &mut egui::Ui, label: &str, fill: Color32| {
        ui.add_sized(
            [w, ui.spacing().interact_size.y.max(25.0)],
            egui::Button::new(egui::RichText::new(label).color(Color32::WHITE)).fill(fill),
        )
        .clicked()
    };
    for (group, items) in GROUPS {
        ui.separator();
        ui.label(group);
        ui.separator();
        for (label, panel) in items {
            let fill = if cx.st.is_open(*panel) { ON } else { OFF };
            if button(ui, label, fill) {
                cx.st.toggle(*panel);
            }
        }
        ui.add_space(5.0);
    }
    ui.separator();
    ui.label("All Panels");
    ui.separator();
    if button(ui, "Show All", OFF) {
        Panel::VIEW.iter().for_each(|p| cx.st.set_open(*p, true));
    }
    if button(ui, "Hide All", OFF) {
        Panel::VIEW.iter().for_each(|p| cx.st.set_open(*p, false));
    }
}
