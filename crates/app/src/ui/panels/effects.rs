//! "Effects" (Python `EffectsPanel`): the screen-effects master switch, scanlines and pixel
//! separation, and one node per effect module with a widget per uniform.
//!
//! Every widget writes the effects state through `set_effect`/`set_effect_params`, so hotkeys,
//! presets and the API show up here, and the int and colour uniforms that Python only sent to
//! the renderer (scanlines/separation mode, matrix options) are real state too.

use std::collections::BTreeMap;
use std::sync::OnceLock;

use dither_core::effects::{descriptors, EffectDescriptor, EffectUniform, PIXEL_SEPARATION_MODES, SCANLINES_MODES};
use dither_kernel::{json, Value};
use eframe::egui::{self, RichText};
use serde_json::Map;

use super::Cx;
use crate::ui::widgets::{self, obj};

/// Module order of the Python registry.
pub const MODULE_ORDER: [&str; 20] = [
    "afterglow",
    "bloom_glow",
    "chromatic_aberration",
    "color_bleeding",
    "dropout_lines",
    "frame_ghosting",
    "glass",
    "interlacing",
    "noise",
    "pillow",
    "rf_interference",
    "rolling_bars",
    "screen_burnin",
    "screen_flicker",
    "vhs_tracking",
    "vignette",
    "scanlines",
    "wiggling",
    "pixel_separation",
    "analog",
];

fn descriptor_table() -> &'static BTreeMap<String, EffectDescriptor> {
    static TABLE: OnceLock<BTreeMap<String, EffectDescriptor>> = OnceLock::new();
    TABLE.get_or_init(descriptors)
}

/// Effects state field a uniform maps to: `u_enable_X` -> `X_enabled`, `u_X` -> `X`.
pub fn uniform_field(uniform: &str) -> String {
    let rest = uniform.strip_prefix("u_").unwrap_or(uniform);
    match rest.strip_prefix("enable_") {
        Some(effect) => format!("{effect}_enabled"),
        None => rest.to_owned(),
    }
}

/// Widget order inside a module node: enable, mode, strength, matrix options, the rest.
pub fn uniform_rank(uniform: &str) -> (u8, &str) {
    let r = if uniform.starts_with("u_enable_") {
        0
    } else if uniform.ends_with("_mode") {
        1
    } else if uniform.ends_with("_strength") || uniform.ends_with("_intensity") {
        2
    } else {
        match uniform {
            "u_matrix_spacing" => 3,
            "u_matrix_inner_square_enabled" => 4,
            "u_matrix_inner_square_size" => 5,
            "u_matrix_background_color" => 6,
            _ => 7,
        }
    };
    (r, uniform)
}

/// Module names in display order: the Python order, then any others.
pub fn module_names() -> Vec<&'static str> {
    let table = descriptor_table();
    let mut names: Vec<&'static str> = MODULE_ORDER.iter().copied().filter(|n| table.contains_key(*n)).collect();
    names.extend(table.keys().map(String::as_str).filter(|n| !MODULE_ORDER.contains(n)));
    names
}

fn set(cx: &mut Cx, field: &str, value: Value) {
    cx.send("set_effect_params", json!({"values": obj(field, value)}));
}

fn slider(ui: &mut egui::Ui, cx: &mut Cx, label: &str, field: &str, value: f64, range: std::ops::RangeInclusive<f64>) {
    let mut v = value;
    if ui.add(egui::Slider::new(&mut v, range).fixed_decimals(3).text(label)).changed() {
        set(cx, field, json!(v));
    }
}

pub fn ui(ui: &mut egui::Ui, cx: &mut Cx) {
    let e = cx.snap.effects.clone();
    let mut master = e.old_screen_enabled;
    if ui.checkbox(&mut master, "Enable Screen Effects").on_hover_text("F3").changed() {
        cx.send("set_effect", json!({"name": "old_screen", "enabled": master}));
    }
    if e.old_screen_enabled {
        ui.separator();
        egui::CollapsingHeader::new("Screen Effects").default_open(true).show(ui, |ui| {
            ui.collapsing("Scanlines", |ui| {
                let modes: Vec<String> = SCANLINES_MODES.iter().map(|s| s.to_string()).collect();
                let cur = e.scanlines_mode.clamp(0, modes.len() as i32 - 1) as usize;
                if let Some(m) = widgets::combo(ui, "scan_mode", "Mode", cur, &modes) {
                    set(cx, "scanlines_mode", json!(m));
                }
                if e.scanlines_mode > 0 {
                    slider(ui, cx, "Intensity", "scanline_intensity", e.scanline_intensity as f64, 0.0..=1.0);
                }
            });
        });
        egui::CollapsingHeader::new("Pixel Separation").default_open(true).show(ui, |ui| {
            let modes: Vec<String> = PIXEL_SEPARATION_MODES.iter().map(|s| s.to_string()).collect();
            let cur = e.pixel_separation_mode.clamp(0, modes.len() as i32 - 1) as usize;
            if let Some(m) = widgets::combo(ui, "sep_mode", "Pixel Separation", cur, &modes) {
                set(cx, "pixel_separation_mode", json!(m));
            }
            if e.pixel_separation_mode > 0 {
                slider(
                    ui,
                    cx,
                    "Separation Strength",
                    "pixel_separation_strength",
                    e.pixel_separation_strength as f64,
                    0.0..=1.0,
                );
            }
            if e.pixel_separation_mode >= 4 {
                ui.collapsing("Matrix Display Options", |ui| {
                    slider(ui, cx, "Pixel Spacing", "matrix_spacing", e.matrix_spacing as f64, 0.0..=0.5);
                    if let Some(c) = widgets::color3(ui, "Background Color", e.matrix_background_color) {
                        set(cx, "matrix_background_color", json!(c));
                    }
                    // Python flipped the flag regardless of the checkbox value; this sets it.
                    let mut inner = e.matrix_inner_square_enabled;
                    if ui.checkbox(&mut inner, "Enable Inner Square Effect").changed() {
                        set(cx, "matrix_inner_square_enabled", json!(inner));
                    }
                    if e.matrix_inner_square_enabled {
                        slider(
                            ui,
                            cx,
                            "Inner Square Size",
                            "matrix_inner_square_size",
                            e.matrix_inner_square_size as f64,
                            0.0..=1.0,
                        );
                    }
                });
            }
        });
    } else {
        ui.label(
            RichText::new("Screen effects are off; most module effects only show while they are on.").weak().small(),
        );
    }

    egui::CollapsingHeader::new("Module Effects").default_open(false).show(ui, |ui| {
        let values = match serde_json::to_value(&e) {
            Ok(Value::Object(m)) => m,
            _ => Map::new(),
        };
        for name in module_names() {
            let desc = &descriptor_table()[name];
            // Tree nodes are named after the modules, as in Python.
            ui.collapsing(name, |ui| module_node(ui, cx, name, desc, &values));
        }
    });
}

fn module_node(ui: &mut egui::Ui, cx: &mut Cx, name: &str, desc: &EffectDescriptor, values: &Map<String, Value>) {
    let mut uniforms: Vec<(&String, &EffectUniform)> = desc.uniforms.iter().collect();
    uniforms.sort_by(|a, b| uniform_rank(a.0).cmp(&uniform_rank(b.0)));
    // Effects with an enable flag but no enable uniform (chromatic aberration) could not be
    // switched on from the Python UI.
    let enable = format!("{name}_enabled");
    if !uniforms.iter().any(|(u, _)| uniform_field(u) == enable) {
        if let Some(on) = values.get(&enable).and_then(Value::as_bool) {
            let mut v = on;
            if ui.checkbox(&mut v, "Enable").changed() {
                set(cx, &enable, json!(v));
            }
        }
    }
    for (uniform, meta) in uniforms {
        let field = uniform_field(uniform);
        let Some(current) = values.get(&field).or(meta.default.as_ref()) else {
            continue;
        };
        let label = if meta.label.is_empty() { uniform.as_str() } else { meta.label.as_str() };
        let (min, max) = (meta.min.unwrap_or(0.0), meta.max.unwrap_or(1.0));
        ui.push_id(uniform, |ui| match meta.kind.as_str() {
            "bool" => {
                let mut v = current.as_bool().unwrap_or(false);
                if ui.checkbox(&mut v, label).changed() {
                    set(cx, &field, json!(v));
                }
            }
            "int" => {
                let mut v = current.as_i64().unwrap_or(min as i64);
                if ui.add(egui::Slider::new(&mut v, min as i64..=max as i64).text(label)).changed() {
                    set(cx, &field, json!(v));
                }
            }
            "color" => {
                let c: [f32; 3] = serde_json::from_value(current.clone()).unwrap_or([0.0; 3]);
                if let Some(c) = widgets::color3(ui, label, c) {
                    set(cx, &field, json!(c));
                }
            }
            _ => slider(ui, cx, label, &field, current.as_f64().unwrap_or(min), min..=max),
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dither_core::EffectsState;

    #[test]
    fn every_uniform_maps_to_an_effects_field() {
        for (name, d) in descriptor_table() {
            for u in d.uniforms.keys() {
                assert!(EffectsState::has_field(&uniform_field(u)), "{name}: {u} -> {}", uniform_field(u));
            }
        }
        assert_eq!(uniform_field("u_enable_glass"), "glass_enabled");
        assert_eq!(uniform_field("u_matrix_inner_square_enabled"), "matrix_inner_square_enabled");
    }

    #[test]
    fn module_order_covers_every_descriptor() {
        let names = module_names();
        assert_eq!(names.len(), descriptor_table().len());
        assert_eq!(names[0], "afterglow");
        assert_eq!(names[names.len() - 1], "analog");
    }

    #[test]
    fn uniforms_sort_like_the_python_registrations() {
        let d = &descriptor_table()["pixel_separation"];
        let mut u: Vec<&str> = d.uniforms.keys().map(String::as_str).collect();
        u.sort_by(|a, b| uniform_rank(a).cmp(&uniform_rank(b)));
        assert_eq!(
            u,
            [
                "u_enable_pixel_separation",
                "u_pixel_separation_mode",
                "u_pixel_separation_strength",
                "u_matrix_spacing",
                "u_matrix_inner_square_enabled",
                "u_matrix_inner_square_size",
                "u_matrix_background_color"
            ]
        );
    }
}
