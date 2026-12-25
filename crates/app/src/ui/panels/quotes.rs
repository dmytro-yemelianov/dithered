//! "Quotes" (Python `QuotePanel`): quote set, the current quote, timing and scrolling.
//!
//! Reads `quote_state`; writes `set_quote_set`, `quote_control`, `quote_settings`. Python's
//! "Module Controls" (previous/next, duration, enable) and "Advanced Settings" (scroll speed,
//! dwell) were dead; here they drive the quote service. Text styling options (gradient, fit,
//! WordArt) appear only if `quote_settings` accepts them.

use dither_kernel::{json, Value};
use eframe::egui::{self, RichText};

use super::Cx;
use crate::ui::data::{i64_of, str_of};
use crate::ui::widgets::{self, Form};

/// `(name, label)` of each set, from `quote_state.sets`.
pub fn sets(state: &Value) -> Vec<(String, String)> {
    state["sets"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|s| {
            let name = str_of(s, &["name"])?;
            let n = i64_of(s, &["count", "quote_count"], 0);
            Some((name.clone(), format!("{name} ({n} quotes)")))
        })
        .collect()
}

pub fn ui(ui: &mut egui::Ui, cx: &mut Cx) {
    let available = cx.specs.has("quote_state");
    if !available {
        widgets::unavailable(ui, "Quotes");
    }
    ui.add_enabled_ui(available, |ui| body(ui, cx));
}

fn body(ui: &mut egui::Ui, cx: &mut Cx) {
    let state = cx.snap.quotes.clone();
    let specs = cx.specs;

    egui::CollapsingHeader::new("Quote Set").default_open(true).show(ui, |ui| {
        let list = sets(&state);
        let current = i64_of(&state, &["set_index", "current_quote_set_index"], 0).max(0) as usize;
        let labels: Vec<String> = list.iter().map(|(_, l)| l.clone()).collect();
        if let Some(i) =
            widgets::combo(ui, "quote_set", "Quote Set", current.min(list.len().saturating_sub(1)), &labels)
        {
            cx.send("set_quote_set", json!({"name": list[i].0}));
        }
        if let Some(set) = state["sets"].get(current) {
            ui.separator();
            ui.label(format!("Language: {}", str_of(set, &["language"]).unwrap_or_else(|| "Unknown".into())));
            if let Some(author) = str_of(set, &["author"]) {
                ui.label(format!("Author: {author}"));
            }
            if let Some(d) = str_of(set, &["description"]).filter(|d| !d.is_empty()) {
                ui.add(egui::Label::new(d).wrap());
            }
        }
    });

    egui::CollapsingHeader::new("Current Quote").default_open(true).show(ui, |ui| {
        let count = i64_of(&state, &["count"], 0);
        if count > 0 {
            ui.label(format!("Quote {} of {count}", i64_of(&state, &["index"], 0) + 1));
        }
        if let Some(text) = str_of(&state, &["current"]).filter(|t| !t.is_empty()) {
            ui.add(egui::Label::new(RichText::new(text).italics()).wrap());
        }
        ui.horizontal(|ui| {
            for (label, action) in [("Previous Quote", "prev"), ("Next Quote", "next")] {
                if ui.add_enabled(specs.has_action("quote_control", action), egui::Button::new(label)).clicked() {
                    cx.send("quote_control", json!({"action": action}));
                }
            }
        });
    });

    let mut form = Form { specs, cmd: "quote_settings", prefix: "quote_", state: &state, acts: cx.acts };

    egui::CollapsingHeader::new("Module Controls").default_open(true).show(ui, |ui| {
        form.checkbox(ui, "Enable Quotes", "enabled", true);
        form.slider_i(ui, "Quote Duration (frames)", "duration", 60..=1800, 300);
        form.combo(ui, "Order", "order", &["sequential", "random"], "sequential");
    });

    egui::CollapsingHeader::new("Text Rendering").default_open(true).show(ui, |ui| {
        // Python showed min(palette size - 1, v) for the colour sliders; the service clamps.
        let mut missing = false;
        if form.supports("gradient_top") {
            form.slider_i(ui, "Gradient Top Color", "gradient_top", 0..=15, 15);
        } else {
            missing = true;
        }
        if form.supports("gradient_bottom") {
            form.slider_i(ui, "Gradient Bottom Color", "gradient_bottom", 0..=15, 8);
        }
        if form.supports("gradient_variability") {
            form.slider_f(ui, "Gradient Variability", "gradient_variability", 0.0..=0.5, 0.0, 3);
        }
        if form.supports("fit_enabled") {
            form.checkbox(ui, "Fit Long Quotes in Panel", "fit_enabled", true);
        } else {
            missing = true;
        }
        form.checkbox(ui, "Scroll Long Quotes", "scroll_enabled", true);
        if missing {
            ui.label(RichText::new("Gradient and fit settings: not available yet").italics().weak());
        }
    });

    let wordart = ["glow_enabled", "shadow_enabled", "extrude_enabled"].iter().any(|k| form.supports(k));
    egui::CollapsingHeader::new("WordArt Effects").default_open(false).show(ui, |ui| {
        if !wordart {
            ui.label(RichText::new("Quote WordArt: not available yet").italics().weak());
            return;
        }
        ui.collapsing("Glow", |ui| {
            if form.checkbox(ui, "Enable Glow", "glow_enabled", false) {
                form.slider_i(ui, "Radius", "glow_radius", 0..=6, 0);
                form.slider_i(ui, "Color Index", "glow_color_idx", 0..=15, 15);
            }
        });
        ui.collapsing("Shadow", |ui| {
            if form.checkbox(ui, "Enable Shadow", "shadow_enabled", false) {
                form.slider_i(ui, "Offset X", "shadow_dx", -4..=4, 1);
                form.slider_i(ui, "Offset Y", "shadow_dy", -4..=4, 1);
                form.slider_i(ui, "Color Index", "shadow_color_idx", 0..=15, 0);
            }
        });
        ui.collapsing("3D Extrude", |ui| {
            if form.checkbox(ui, "Enable 3D Extrude", "extrude_enabled", false) {
                form.slider_i(ui, "Depth", "extrude_depth", 0..=8, 0);
                form.slider_i(ui, "Offset X", "extrude_dx", -4..=4, 1);
                form.slider_i(ui, "Offset Y", "extrude_dy", -4..=4, 1);
                form.slider_i(ui, "Color Index", "extrude_color_idx", 0..=15, 8);
            }
        });
    });

    egui::CollapsingHeader::new("Advanced Settings").default_open(false).show(ui, |ui| {
        ui.label("Advanced Styling");
        ui.separator();
        let (lo, hi) = specs.bounds("quote_settings", "scroll_speed");
        let range = lo.unwrap_or(1.0) as i64..=hi.unwrap_or(32.0) as i64;
        form.slider_i(ui, "Scroll Speed (px/tick)", "scroll_speed", range, 1);
        form.slider_i(ui, "Scroll Dwell Frames", "scroll_dwell", 0..=300, 60);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn set_labels_show_quote_counts() {
        let s = json!({"sets": [{"name": "English Default", "count": 15}, {"name": "Gaming", "quote_count": 26}, {"x": 1}]});
        assert_eq!(
            sets(&s),
            vec![
                ("English Default".to_owned(), "English Default (15 quotes)".to_owned()),
                ("Gaming".to_owned(), "Gaming (26 quotes)".to_owned())
            ]
        );
    }
}
