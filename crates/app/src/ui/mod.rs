//! egui interface (port of the ImGui panels in `modern_dither/ui/panels` and the menu bar in
//! `managers/ui_manager.py`).
//!
//! Panels only read service state and send commands; they never change state directly. Each
//! frame: gather a [`data::Snapshot`], draw the menu bar and the open panels from it while
//! queueing commands in [`data::Actions`], then send those commands through the host (errors
//! become notices). Panel visibility and edit buffers are UI-only state kept in [`UiState`].

mod data;
mod menu_bar;
mod panels;
mod widgets;

use std::collections::HashMap;

use eframe::egui::{self, Color32, CornerRadius, Stroke};

use crate::host::Host;
use data::{Actions, Snapshot, Specs, Wants};
pub use panels::Panel;

pub struct UiState {
    notices: Vec<(String, f64)>,
    /// Whether the overlay menu is shown (mirrors the menu service, read by the renderer and
    /// the hotkeys).
    pub menu_visible: bool,
    /// Visibility per panel, indexed by `Panel as usize`.
    panels: [bool; Panel::COUNT],
    /// Command catalogue, read on the first frame.
    specs: Option<Specs>,
    /// In-progress values of sliders that commit on release.
    drag: HashMap<&'static str, f64>,
    /// The shader whose "Shader Controls" window the user closed (it reopens for the next shader).
    shader_closed_for: Option<String>,
    /// Keybinding filter in the Settings panel.
    kb_filter: String,
    /// Asset folder shown in the Assets panel (resolved once).
    asset_root: Option<String>,
    show_about: bool,
}

impl Default for UiState {
    fn default() -> Self {
        let mut panels = [false; Panel::COUNT];
        // Python: every panel starts hidden except "Panel Controls".
        panels[Panel::PanelControls as usize] = true;
        #[cfg(not(target_arch = "wasm32"))]
        if let Ok(list) = std::env::var("DITHERGL_PANELS") {
            apply_panel_list(&mut panels, &list);
        }
        Self {
            notices: Vec::new(),
            menu_visible: false,
            panels,
            specs: None,
            drag: HashMap::new(),
            shader_closed_for: None,
            kb_filter: String::new(),
            asset_root: None,
            show_about: false,
        }
    }
}

impl UiState {
    pub fn notice(&mut self, text: String) {
        self.notices.push((text, f64::NAN));
        if self.notices.len() > 5 {
            self.notices.remove(0);
        }
    }

    pub fn is_open(&self, panel: Panel) -> bool {
        self.panels[panel as usize]
    }

    pub fn set_open(&mut self, panel: Panel, open: bool) {
        self.panels[panel as usize] = open;
    }

    pub fn toggle(&mut self, panel: Panel) {
        self.panels[panel as usize] ^= true;
    }
}

/// `DITHERGL_PANELS=display,effects` (View-menu labels, case-insensitive; `all`, `none`) sets
/// which panels are open at startup, for scripted screenshots and demos.
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
fn apply_panel_list(panels: &mut [bool; Panel::COUNT], list: &str) {
    for item in list.split(',').map(|s| s.trim().to_lowercase()).filter(|s| !s.is_empty()) {
        match item.as_str() {
            "all" => Panel::VIEW.iter().for_each(|p| panels[*p as usize] = true),
            "none" => panels.iter_mut().for_each(|p| *p = false),
            name => {
                let hit = Panel::VIEW.iter().chain([Panel::PanelControls].iter()).find(|p| {
                    p.label().to_lowercase() == name
                        || p.title().to_lowercase() == name
                        || (**p == Panel::VideoControls && name == "video")
                });
                match hit {
                    Some(p) => panels[*p as usize] = true,
                    None => log::warn!("DITHERGL_PANELS: unknown panel '{name}'"),
                }
            }
        }
    }
}

/// Panel window background: Python's WindowBg (0.1, 0.1, 0.1, 0.9).
pub const PANEL_FILL: Color32 = Color32::from_rgba_premultiplied(23, 23, 23, 230);

fn grey(v: f32) -> Color32 {
    let c = (v * 255.0).round() as u8;
    Color32::from_rgb(c, c, c)
}

/// Compact dark style after the Python ImGui theme: square corners, 0.1 grey translucent
/// windows, 0.2/0.3/0.4 frames and 0.25/0.35/0.45 buttons.
pub fn style(ctx: &egui::Context) {
    use egui::{FontId, TextStyle};
    ctx.set_visuals(egui::Visuals::dark());
    ctx.style_mut(|s| {
        let v = &mut s.visuals;
        v.window_corner_radius = CornerRadius::ZERO;
        v.menu_corner_radius = CornerRadius::ZERO;
        // Menus and popups are opaque; panel windows use PANEL_FILL (Python's 0.9 alpha).
        v.window_fill = grey(0.1);
        v.panel_fill = Color32::from_rgb(36, 36, 36);
        v.window_stroke = Stroke::new(1.0, grey(0.3));
        v.window_shadow = egui::Shadow::NONE;
        v.popup_shadow = egui::Shadow::NONE;
        v.extreme_bg_color = grey(0.15);
        v.slider_trailing_fill = true;
        for (w, frame, button) in [
            (&mut v.widgets.inactive, 0.2, 0.25),
            (&mut v.widgets.hovered, 0.3, 0.35),
            (&mut v.widgets.active, 0.4, 0.45),
            (&mut v.widgets.open, 0.3, 0.35),
        ] {
            w.bg_fill = grey(frame);
            w.weak_bg_fill = grey(button);
            w.corner_radius = CornerRadius::ZERO;
            w.expansion = 0.0;
        }
        v.widgets.noninteractive.corner_radius = CornerRadius::ZERO;
        let sp = &mut s.spacing;
        sp.item_spacing = egui::vec2(6.0, 3.0);
        sp.button_padding = egui::vec2(5.0, 1.0);
        sp.interact_size.y = 18.0;
        sp.window_margin = egui::Margin::same(6);
        sp.menu_margin = egui::Margin::same(4);
        sp.slider_width = 150.0;
        sp.combo_width = 150.0;
        sp.indent = 14.0;
        s.text_styles = [
            (TextStyle::Small, FontId::proportional(10.0)),
            (TextStyle::Body, FontId::proportional(13.0)),
            (TextStyle::Button, FontId::proportional(13.0)),
            (TextStyle::Heading, FontId::proportional(15.0)),
            (TextStyle::Monospace, FontId::monospace(12.0)),
        ]
        .into();
    });
}

pub fn draw(host: &mut Host, ctx: &egui::Context) {
    notices(host, ctx);
    let specs = host.ui.specs.take().unwrap_or_else(|| Specs::from_kernel(&host.kernel));
    let wants = Wants {
        assets: host.ui.is_open(Panel::Assets),
        presets: host.ui.is_open(Panel::Presets),
        quotes: host.ui.is_open(Panel::Quotes),
        video: host.ui.is_open(Panel::VideoControls),
        recording: host.ui.is_open(Panel::Recording),
    };
    let snap = Snapshot::gather(&mut host.kernel, &specs, wants);
    // The renderer and the PageUp/PageDown/Enter keys follow the menu service, even with the UI hidden.
    host.ui.menu_visible = snap.menu_visible().unwrap_or(false);
    let mut acts = Actions::default();
    if snap.view.ui_visible {
        menu_bar::draw(ctx, &mut host.ui, &specs, &snap, &mut acts);
        panels::draw_all(ctx, &mut host.ui, &specs, &snap, &mut acts);
    }
    host.ui.specs = Some(specs);
    for (method, params) in acts.calls {
        host.send(ctx, &method, params);
    }
}

fn notices(host: &mut Host, ctx: &egui::Context) {
    let now = ctx.input(|i| i.time);
    host.ui.notices.retain_mut(|(_, t)| {
        if t.is_nan() {
            *t = now;
        }
        now - *t < 4.0
    });
    if host.ui.notices.is_empty() {
        return;
    }
    egui::Area::new(egui::Id::new("notices")).anchor(egui::Align2::RIGHT_BOTTOM, [-12.0, -12.0]).show(ctx, |ui| {
        for (text, _) in &host.ui.notices {
            egui::Frame::popup(ui.style()).show(ui, |ui| {
                ui.label(text);
            });
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn panel_list_from_the_environment() {
        let mut p = [false; Panel::COUNT];
        apply_panel_list(&mut p, "Display, video ,pipeline order,bogus");
        assert!(p[Panel::Display as usize] && p[Panel::VideoControls as usize] && p[Panel::Pipeline as usize]);
        assert!(!p[Panel::Effects as usize]);
        apply_panel_list(&mut p, "none,all");
        assert!(Panel::VIEW.iter().all(|x| p[*x as usize]) && !p[Panel::PanelControls as usize]);
    }
}
