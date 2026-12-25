//! "Shader Controls" (Python `_render_shader_controls`): the active shader asset's card,
//! presets and controls. Shown while a shader asset is loaded; closing it hides it until the
//! next shader loads (Python ignored the close button). Reads `shader_state`; writes
//! `set_shader_uniform`, `apply_shader_preset` and `set_shader_input` (the channel textures).

use dither_kernel::{json, Value};
use eframe::egui::{self, RichText};

use super::Cx;
use crate::ui::data::{f64_of, str_of};
use crate::ui::widgets;

pub fn window(ctx: &egui::Context, cx: &mut Cx) {
    let Some(name) = str_of(&cx.snap.shader, &["name"]) else {
        return;
    };
    if cx.st.shader_closed_for.as_deref() == Some(name.as_str()) {
        return;
    }
    let mut open = true;
    egui::Window::new("Shader Controls")
        .open(&mut open)
        .default_pos([175.0, 780.0])
        .default_size([360.0, 320.0])
        .vscroll(true)
        .frame(super::panel_frame(ctx, crate::ui::PANEL_FILL))
        .show(ctx, |ui| body(ui, cx, &name));
    if !open {
        cx.st.shader_closed_for = Some(name);
    }
}

pub fn body(ui: &mut egui::Ui, cx: &mut Cx, name: &str) {
    let shader = cx.snap.shader.clone();
    let card = shader.get("card").cloned().unwrap_or_default();
    let values = shader.get("values").cloned().unwrap_or_default();
    ui.heading(str_of(&card, &["title", "name"]).unwrap_or_else(|| name.to_owned()));
    if let Some(d) = str_of(&card, &["description"]) {
        ui.add(egui::Label::new(d).wrap());
    }
    ui.separator();

    egui::CollapsingHeader::new("Channels").default_open(true).show(ui, |ui| {
        ui.label("Bind textures to iChannel1..iChannel3");
        let images: Vec<String> = shader["images"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|i| i["path"].as_str().map(str::to_owned))
            .collect();
        let enabled = cx.specs.has("set_shader_input");
        for ch in 1..=3 {
            let key = format!("iChannel{ch}");
            let bound = card["inputs"][&key].as_str().map(str::to_owned);
            let mut choice = bound.clone();
            ui.add_enabled_ui(enabled, |ui| {
                egui::ComboBox::from_label(&key).selected_text(bound.as_deref().unwrap_or("(none)")).show_ui(
                    ui,
                    |ui| {
                        ui.selectable_value(&mut choice, None, "(none)");
                        for path in &images {
                            ui.selectable_value(&mut choice, Some(path.clone()), path);
                        }
                    },
                );
            });
            if choice != bound {
                cx.send("set_shader_input", json!({"channel": ch, "asset": choice}));
            }
        }
        if !enabled {
            ui.label(RichText::new("Changing channel textures: not available").italics().weak());
        } else if images.is_empty() {
            ui.label(RichText::new("No image assets to bind (open one with File > Open)").italics().weak());
        }
    });

    if let Some(presets) = card["presets"].as_object().filter(|p| !p.is_empty()) {
        egui::CollapsingHeader::new("Presets").default_open(true).show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                for (key, p) in presets {
                    let label = str_of(p, &["name"]).unwrap_or_else(|| key.clone());
                    let mut r = ui.button(label);
                    if let Some(d) = str_of(p, &["description"]) {
                        r = r.on_hover_text(d);
                    }
                    if r.clicked() {
                        cx.send("apply_shader_preset", json!({"name": key}));
                    }
                }
            });
        });
    }

    egui::CollapsingHeader::new("Controls").default_open(true).show(ui, |ui| {
        for ctrl in card["controls"].as_array().into_iter().flatten() {
            let Some(uniform) = str_of(ctrl, &["uniform"]) else {
                continue;
            };
            let label = str_of(ctrl, &["label"]).unwrap_or_else(|| uniform.clone());
            let current = values.get(&uniform).or_else(|| ctrl.get("default")).cloned().unwrap_or(Value::Null);
            let kind = str_of(ctrl, &["type"]).unwrap_or_else(|| "float".into());
            if let Some(v) = control(ui, &uniform, &label, &kind, ctrl, &current) {
                cx.send("set_shader_uniform", json!({"name": uniform, "value": v}));
            }
        }
    });
}

/// One control widget; returns the new value when edited.
fn control(ui: &mut egui::Ui, uniform: &str, label: &str, kind: &str, ctrl: &Value, current: &Value) -> Option<Value> {
    ui.push_id(uniform, |ui| match kind {
        "int" => {
            let (lo, hi) = (f64_of(ctrl, &["min"], 0.0) as i64, f64_of(ctrl, &["max"], 100.0) as i64);
            let mut v = current.as_i64().or_else(|| current.as_f64().map(|f| f as i64)).unwrap_or(lo);
            ui.add(egui::Slider::new(&mut v, lo..=hi).text(label)).changed().then(|| json!(v))
        }
        "bool" => {
            let mut v = current.as_bool().or_else(|| current.as_f64().map(|f| f != 0.0)).unwrap_or(false);
            ui.checkbox(&mut v, label).changed().then(|| json!(v))
        }
        "color" => {
            let c: Vec<f32> = current
                .as_array()
                .map(|a| a.iter().filter_map(|x| x.as_f64().map(|f| f as f32)).collect())
                .unwrap_or_default();
            let rgb =
                [c.first().copied().unwrap_or(0.0), c.get(1).copied().unwrap_or(0.0), c.get(2).copied().unwrap_or(0.0)];
            widgets::color3(ui, label, rgb).map(|n| json!(n))
        }
        _ => {
            let (lo, hi) = (f64_of(ctrl, &["min"], 0.0), f64_of(ctrl, &["max"], 1.0));
            let mut v = current.as_f64().unwrap_or(lo);
            ui.add(egui::Slider::new(&mut v, lo..=hi).fixed_decimals(3).text(label)).changed().then(|| json!(v))
        }
    })
    .inner
}
