//! "Overlay Menu Settings" (Python `MenuPanel`): visibility, navigation, menu sets, layout,
//! blink and WordArt of the retro overlay menu.
//!
//! Reads `menu_state`; writes `menu_set_visible`, `menu_navigate`, `menu_confirm`, `menu_back`,
//! `menu_set`, `menu_load_json` and `menu_settings` (`style` is merged one level deep, so the
//! WordArt block is always sent whole).

use dither_kernel::{json, Value};
use eframe::egui::{self, RichText};

use super::Cx;
use crate::ui::data::{bool_of, f64_of, i64_of, str_of};
use crate::ui::widgets::{self, obj, GREEN, RED};

const BLINK_MODES: [&str; 3] = ["off", "text", "invert"];

/// Menu files tried by "Load From File" (Python loaded `modern_dither/assets/menus.json`).
pub const MENU_FILES: [&str; 4] = [
    "assets/menus.json",
    "modern_dither/assets/menus.json",
    "../assets/menus.json",
    "../modern_dither/assets/menus.json",
];

/// `menu_settings {style: {wordart: <current with key = value>}}`.
pub fn wordart_params(current: &Value, key: &str, value: Value) -> Value {
    let mut wa = current.as_object().cloned().unwrap_or_default();
    wa.insert(key.to_owned(), value);
    json!({"style": {"wordart": wa}})
}

fn style_set(cx: &mut Cx, key: &str, value: Value) {
    cx.send("menu_settings", json!({"style": obj(key, value)}));
}

#[cfg(not(target_arch = "wasm32"))]
fn read_menu_file() -> Result<String, String> {
    MENU_FILES
        .iter()
        .find_map(|p| std::fs::read_to_string(p).ok())
        .ok_or_else(|| format!("No menu file found (tried {})", MENU_FILES.join(", ")))
}

#[cfg(target_arch = "wasm32")]
fn read_menu_file() -> Result<String, String> {
    Err("Loading menu files is not available on the web".into())
}

pub fn ui(ui: &mut egui::Ui, cx: &mut Cx) {
    let available = cx.specs.has("menu_state");
    if !available {
        widgets::unavailable(ui, "Overlay menu");
    }
    ui.add_enabled_ui(available, |ui| body(ui, cx));
}

fn body(ui: &mut egui::Ui, cx: &mut Cx) {
    let m = cx.snap.menu.clone();
    let style = m.get("style").cloned().unwrap_or_default();
    let visible = bool_of(&m, &["visible"], false);

    let mut v = visible;
    if ui.checkbox(&mut v, "Show Overlay Menu").changed() {
        cx.send("menu_set_visible", json!({"visible": v}));
    }
    let mut cal = bool_of(&m, &["calendar"], false);
    if ui.checkbox(&mut cal, "Show Calendar").changed() {
        cx.send("menu_settings", json!({"calendar": cal}));
    }

    // Auto-play walks the menu by itself (optionally while recording).
    let autoplay = bool_of(&m, &["autoplay"], false);
    let with_rec = bool_of(&m, &["autoplay_with_recording"], false);
    ui.horizontal(|ui| {
        if !autoplay {
            if ui.button("Auto-play").clicked() {
                cx.send("menu_settings", json!({"autoplay": true, "autoplay_with_recording": false}));
            }
            if ui.button("Auto-play + Record").clicked() {
                cx.send("menu_settings", json!({"autoplay": true, "autoplay_with_recording": true}));
            }
        } else {
            if ui.button("Stop Auto-play").clicked() {
                cx.send("menu_settings", json!({"autoplay": false}));
            }
            if with_rec && cx.snap.recording_status().as_deref() == Some("recording") {
                ui.label(RichText::new("RECORDING").color(RED).strong());
            }
        }
    });
    if autoplay {
        let mut speed = i64_of(
            &m,
            &["autoplay_speed", "autoplay_delay_base"],
            cx.st.drag.get("menu_autoplay_speed").map_or(60, |v| *v as i64),
        );
        if ui.add(egui::Slider::new(&mut speed, 20..=120).text("Navigation Speed")).changed() {
            cx.st.drag.insert("menu_autoplay_speed", speed as f64);
            cx.send("menu_settings", json!({"autoplay_speed": speed}));
        }
        ui.label("(Lower = Faster navigation)");
        if with_rec {
            let fps = f64_of(&cx.snap.recording, &["fps"], 30.0);
            ui.label(format!("Recording at {fps:.0} FPS"));
            ui.label("Video timing will match live autoplay");
        }
    }

    ui.separator();
    ui.horizontal(|ui| {
        for (label, dir) in [("Up", "up"), ("Down", "down")] {
            if ui.button(label).clicked() {
                if !visible {
                    cx.send("menu_set_visible", json!({"visible": true}));
                }
                cx.send("menu_navigate", json!({"direction": dir}));
            }
        }
        if ui.button("Confirm").clicked() {
            cx.send("menu_confirm", json!({}));
        }
        if ui.button("Close").clicked() {
            cx.send("menu_set_visible", json!({"visible": false}));
        }
        if bool_of(&m, &["can_go_back"], false) && ui.button("Back").clicked() {
            cx.send("menu_back", json!({}));
        }
    });
    if let Some(items) = m["items"].as_array().filter(|i| !i.is_empty()) {
        let selected = i64_of(&m, &["selected"], -1);
        egui::CollapsingHeader::new(format!("Items ({})", items.len())).id_salt("menu_items").show(ui, |ui| {
            for (i, item) in items.iter().enumerate() {
                let text = item.as_str().unwrap_or_default();
                if i as i64 == selected {
                    ui.label(RichText::new(format!("> {text}")).color(GREEN));
                } else {
                    ui.label(format!("  {text}"));
                }
            }
        });
    }

    let mut blink = i64_of(&style, &["blink_period"], 30);
    if ui.add(egui::Slider::new(&mut blink, 2..=120).text("Blink Period (frames)")).changed() {
        style_set(cx, "blink_period", json!(blink));
    }

    let sets: Vec<String> = m["sets"]
        .as_array()
        .map(|a| a.iter().filter_map(|s| str_of(s, &["name"]).or_else(|| s.as_str().map(str::to_owned))).collect())
        .unwrap_or_default();
    if sets.is_empty() {
        ui.label("No menu sets loaded. Click 'Load From File' to load.");
    } else {
        let cur = (i64_of(&m, &["set_index"], 0).max(0) as usize).min(sets.len() - 1);
        if let Some(i) = widgets::combo(ui, "menu_set", "Menu Set", cur, &sets) {
            cx.send("menu_set", json!({"name": sets[i]}));
        }
    }
    if ui
        .add_enabled(cx.specs.has("menu_load_json"), egui::Button::new("Load From File"))
        .on_hover_text(MENU_FILES[1])
        .clicked()
    {
        match read_menu_file() {
            Ok(text) => cx.send("menu_load_json", json!({"json": text})),
            Err(e) => cx.st.notice(e),
        }
    }

    ui.separator();
    ui.label("Menu Layout");
    let mut gap = i64_of(&style, &["line_gap"], 8);
    if ui.add(egui::Slider::new(&mut gap, 0..=24).text("Line Spacing (px)")).changed() {
        style_set(cx, "line_gap", json!(gap));
    }
    let mut leaf = i64_of(&style, &["leaf_line_gap"], 2);
    if ui.add(egui::Slider::new(&mut leaf, 0..=12).text("Article Line Spacing (px)")).changed() {
        style_set(cx, "leaf_line_gap", json!(leaf));
    }
    let mode = str_of(&style, &["blink_mode"]).unwrap_or_else(|| "invert".into());
    let modes: Vec<String> = BLINK_MODES.iter().map(|s| s.to_string()).collect();
    if let Some(i) = widgets::combo(
        ui,
        "blink_mode",
        "Selected Blink",
        BLINK_MODES.iter().position(|b| *b == mode).unwrap_or(2),
        &modes,
    ) {
        style_set(cx, "blink_mode", json!(BLINK_MODES[i]));
    }
    let mut inline = bool_of(&style, &["inline_options"], true);
    if ui.checkbox(&mut inline, "Show Option Values Inline").changed() {
        style_set(cx, "inline_options", json!(inline));
    }

    ui.separator();
    ui.label("Menu Text Effects");
    let wordart = bool_of(&m, &["wordart"], false);
    let mut wa_on = wordart;
    if ui.checkbox(&mut wa_on, "Enable WordArt").changed() {
        cx.send("menu_settings", json!({"wordart": wa_on}));
    }
    let mut grad = bool_of(&style, &["gradient_enabled"], false);
    if ui.checkbox(&mut grad, "Text Gradient").changed() {
        style_set(cx, "gradient_enabled", json!(grad));
    }
    ui.label("Menu ASCII Header");
    if ui.button("Shuffle Header").clicked() {
        cx.send("menu_settings", json!({"refresh_header": true}));
    }

    // Glow, shadow and extrude only take effect while WordArt is on (as in Python).
    let wa = style.get("wordart").cloned().unwrap_or_default();
    ui.add_enabled_ui(wordart, |ui| {
        let flag = |ui: &mut egui::Ui, cx: &mut Cx, label: &str, key: &str| -> bool {
            let mut on = bool_of(&wa, &[key], false);
            if ui.checkbox(&mut on, label).changed() {
                cx.send("menu_settings", wordart_params(&wa, key, json!(on)));
            }
            on && wordart
        };
        let int = |ui: &mut egui::Ui,
                   cx: &mut Cx,
                   label: &str,
                   key: &str,
                   range: std::ops::RangeInclusive<i64>,
                   default: i64| {
            let mut v = i64_of(&wa, &[key], default);
            if ui.add(egui::Slider::new(&mut v, range).text(label)).changed() {
                cx.send("menu_settings", wordart_params(&wa, key, json!(v)));
            }
        };
        if flag(ui, cx, "Glow", "glow_enabled") {
            int(ui, cx, "Glow Radius", "glow_radius", 0..=6, 0);
            int(ui, cx, "Glow Color Index", "glow_color_idx", 0..=15, 15);
        }
        if flag(ui, cx, "Shadow", "shadow_enabled") {
            int(ui, cx, "Shadow DX", "shadow_dx", -4..=4, 1);
            int(ui, cx, "Shadow DY", "shadow_dy", -4..=4, 1);
            int(ui, cx, "Shadow Color Index", "shadow_color_idx", 0..=15, 0);
        }
        if flag(ui, cx, "3D Extrude", "extrude_enabled") {
            int(ui, cx, "Extrude Depth", "extrude_depth", 0..=8, 0);
            int(ui, cx, "Extrude DX", "extrude_dx", -4..=4, 1);
            int(ui, cx, "Extrude DY", "extrude_dy", -4..=4, 1);
            int(ui, cx, "Extrude Color Index", "extrude_color_idx", 0..=15, 8);
        }
    });
    ui.label(RichText::new("Background contrast and header sources: not available yet").italics().weak());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wordart_is_sent_whole() {
        let cur = json!({"glow_enabled": true, "glow_radius": 2, "shadow_dx": 1});
        assert_eq!(
            wordart_params(&cur, "glow_radius", json!(4)),
            json!({"style": {"wordart": {"glow_enabled": true, "glow_radius": 4, "shadow_dx": 1}}})
        );
        assert_eq!(
            wordart_params(&Value::Null, "shadow_dx", json!(-1)),
            json!({"style": {"wordart": {"shadow_dx": -1}}})
        );
    }
}
