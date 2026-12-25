//! Small widget helpers shared by the panels.

use std::collections::HashMap;
use std::ops::RangeInclusive;

use dither_kernel::{json, Value};
use eframe::egui::{self, Color32, RichText};

use super::data::{find, spellings, Actions, Specs};

/// ImGui-style warning colours used by the Python panels.
pub const RED: Color32 = Color32::from_rgb(255, 128, 128);
pub const GREEN: Color32 = Color32::from_rgb(51, 204, 51);
pub const YELLOW: Color32 = Color32::from_rgb(255, 255, 77);
pub const FOLDER_BLUE: Color32 = Color32::from_rgb(179, 179, 255);

/// "<what> is not available yet" note shown above a greyed-out panel.
pub fn unavailable(ui: &mut egui::Ui, what: &str) {
    ui.label(RichText::new(format!("{what}: not available yet")).italics().color(YELLOW));
    ui.separator();
}

/// A slider that commits only when the drag ends (or on a click / keyboard change), so
/// dragging "Pixel Width" does not resize the window and the canvas on every tick.
/// `drag` holds the in-progress values between frames.
pub fn slider_on_release(
    ui: &mut egui::Ui,
    drag: &mut HashMap<&'static str, f64>,
    key: &'static str,
    current: f64,
    range: RangeInclusive<f64>,
    label: &str,
) -> Option<f64> {
    let mut v = drag.get(key).copied().unwrap_or(current);
    let r = ui.add(egui::Slider::new(&mut v, range).integer().text(label));
    commit_on_release(drag, key, v, r.dragged(), r.drag_stopped(), r.changed())
}

/// The decision part of [`slider_on_release`] (pure, for tests).
pub fn commit_on_release(
    drag: &mut HashMap<&'static str, f64>,
    key: &'static str,
    value: f64,
    dragged: bool,
    drag_stopped: bool,
    changed: bool,
) -> Option<f64> {
    if drag_stopped {
        let v = drag.remove(key).map_or(value, |held| if changed { value } else { held });
        return Some(v);
    }
    if dragged {
        drag.insert(key, value);
        return None;
    }
    drag.remove(key);
    changed.then_some(value)
}

/// Colour swatch button followed by a label; returns the new colour when edited.
pub fn color3(ui: &mut egui::Ui, label: &str, rgb: [f32; 3]) -> Option<[f32; 3]> {
    let mut c = rgb;
    let changed = ui.horizontal(|ui| {
        let r = ui.color_edit_button_rgb(&mut c);
        ui.label(label);
        r.changed()
    });
    changed.inner.then_some(c)
}

/// Combo box over `options`; returns the newly picked index.
pub fn combo(ui: &mut egui::Ui, id: &str, label: &str, current: usize, options: &[String]) -> Option<usize> {
    let mut picked = current;
    egui::ComboBox::new(id, label).selected_text(options.get(current).cloned().unwrap_or_default()).show_ui(ui, |ui| {
        for (i, o) in options.iter().enumerate() {
            ui.selectable_value(&mut picked, i, o);
        }
    });
    (picked != current).then_some(picked)
}

/// Opens a folder in the system file manager (the Python app only did this on Windows).
#[cfg(not(target_arch = "wasm32"))]
pub fn open_folder(path: &str) -> Result<(), String> {
    let dir = std::path::Path::new(path);
    if !dir.exists() {
        std::fs::create_dir_all(dir).map_err(|e| format!("{path}: {e}"))?;
    }
    let program = if cfg!(target_os = "macos") {
        "open"
    } else if cfg!(target_os = "windows") {
        "explorer"
    } else {
        "xdg-open"
    };
    std::process::Command::new(program).arg(dir).spawn().map(|_| ()).map_err(|e| format!("{program}: {e}"))
}

#[cfg(target_arch = "wasm32")]
pub fn open_folder(_path: &str) -> Result<(), String> {
    Err("Opening folders is not available on the web".into())
}

/// `{key: value}`.
pub fn obj(key: &str, value: Value) -> Value {
    let mut m = serde_json::Map::new();
    m.insert(key.to_owned(), value);
    Value::Object(m)
}

/// How a settings command takes a key: as its own parameter, or inside an object parameter.
#[derive(Debug, Clone, PartialEq)]
enum Key {
    Direct(String),
    Nested(&'static str, String),
}

/// Widgets bound to a settings command (`quote_settings`, `menu_settings`, ...). Each widget
/// reads its value from `state` under `name` or `prefix + name`, and on change sends
/// `cmd {key: value}` with whichever spelling the command declares. Widgets whose key the
/// command does not take are drawn disabled.
pub struct Form<'a> {
    pub specs: &'a Specs,
    pub cmd: &'static str,
    pub prefix: &'static str,
    pub state: &'a Value,
    pub acts: &'a mut Actions,
}

impl Form<'_> {
    fn key(&self, name: &str) -> Option<Key> {
        let names = spellings(self.prefix, name);
        let cands: Vec<&str> = names.iter().map(String::as_str).collect();
        if let Some(k) = self.specs.pick(self.cmd, &cands) {
            return Some(Key::Direct(k.to_owned()));
        }
        for outer in ["values", "settings"] {
            if self.specs.schema(self.cmd, outer).is_some_and(|s| s["type"] == "object") {
                return Some(Key::Nested(outer, name.to_owned()));
            }
        }
        None
    }

    pub fn supports(&self, name: &str) -> bool {
        self.key(name).is_some()
    }

    pub fn value(&self, name: &str) -> Option<&Value> {
        let names = spellings(self.prefix, name);
        find(self.state, &[names[0].as_str(), names[1].as_str()])
    }

    pub fn set(&mut self, name: &str, value: Value) {
        match self.key(name) {
            Some(Key::Direct(k)) => self.acts.send(self.cmd, obj(&k, value)),
            Some(Key::Nested(outer, k)) => self.acts.send(self.cmd, obj(outer, obj(&k, value))),
            None => {}
        }
    }

    pub fn checkbox(&mut self, ui: &mut egui::Ui, label: &str, name: &str, default: bool) -> bool {
        let mut v =
            self.value(name).and_then(|x| x.as_bool().or_else(|| x.as_f64().map(|f| f != 0.0))).unwrap_or(default);
        if ui.add_enabled(self.supports(name), egui::Checkbox::new(&mut v, label)).changed() {
            self.set(name, json!(v));
        }
        v
    }

    pub fn slider_i(
        &mut self,
        ui: &mut egui::Ui,
        label: &str,
        name: &str,
        range: RangeInclusive<i64>,
        default: i64,
    ) -> i64 {
        let mut v = self
            .value(name)
            .and_then(|x| x.as_i64().or_else(|| x.as_f64().map(|f| f.round() as i64)))
            .unwrap_or(default);
        if ui.add_enabled(self.supports(name), egui::Slider::new(&mut v, range).text(label)).changed() {
            self.set(name, json!(v));
        }
        v
    }

    pub fn slider_f(
        &mut self,
        ui: &mut egui::Ui,
        label: &str,
        name: &str,
        range: RangeInclusive<f64>,
        default: f64,
        decimals: usize,
    ) -> f64 {
        let mut v = self.value(name).and_then(Value::as_f64).unwrap_or(default);
        let slider = egui::Slider::new(&mut v, range).fixed_decimals(decimals).text(label);
        if ui.add_enabled(self.supports(name), slider).changed() {
            self.set(name, json!(v));
        }
        v
    }

    pub fn combo(&mut self, ui: &mut egui::Ui, label: &str, name: &str, options: &[&str], default: &str) -> String {
        let current = self.value(name).and_then(Value::as_str).unwrap_or(default).to_owned();
        let idx = options.iter().position(|o| *o == current).unwrap_or(0);
        let opts: Vec<String> = options.iter().map(|s| s.to_string()).collect();
        let id = format!("{}{}", self.cmd, name);
        let picked = ui.add_enabled_ui(self.supports(name), |ui| combo(ui, &id, label, idx, &opts)).inner;
        match picked {
            Some(i) => {
                self.set(name, json!(options[i]));
                options[i].to_owned()
            }
            None => current,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dither_kernel::CommandSpec;

    #[test]
    fn deferred_slider_commits_on_release_only() {
        let mut drag = HashMap::new();
        // Dragging: hold the value, send nothing.
        assert_eq!(commit_on_release(&mut drag, "w", 300.0, true, false, true), None);
        assert_eq!(drag.get("w"), Some(&300.0));
        assert_eq!(commit_on_release(&mut drag, "w", 320.0, true, false, true), None);
        // Release: commit the held value even if the slider did not move this frame.
        assert_eq!(commit_on_release(&mut drag, "w", 192.0, false, true, false), Some(320.0));
        assert!(drag.is_empty());
        // A click (no drag) commits immediately.
        assert_eq!(commit_on_release(&mut drag, "w", 64.0, false, false, true), Some(64.0));
        assert_eq!(commit_on_release(&mut drag, "w", 64.0, false, false, false), None);
    }

    #[test]
    fn form_uses_the_spelling_the_command_declares() {
        let mut specs = Specs::default();
        specs.insert(CommandSpec::new("quote_settings", "").param("quote_glow_radius", json!({"type": "integer"})));
        specs.insert(CommandSpec::new("menu_settings", "").param("values", json!({"type": "object"})));
        let state = json!({"settings": {"glow_radius": 2}});
        let mut acts = Actions::default();
        let mut f = Form { specs: &specs, cmd: "quote_settings", prefix: "quote_", state: &state, acts: &mut acts };
        assert_eq!(f.value("glow_radius"), Some(&json!(2)));
        assert!(f.supports("glow_radius"));
        assert!(!f.supports("shadow_dx"));
        f.set("glow_radius", json!(3));
        f.set("shadow_dx", json!(1)); // not supported: dropped
        let mut g = Form { specs: &specs, cmd: "menu_settings", prefix: "menu_", state: &state, acts: &mut acts };
        g.set("line_gap", json!(4));
        assert_eq!(
            acts.calls,
            vec![
                ("quote_settings".to_owned(), json!({"quote_glow_radius": 3})),
                ("menu_settings".to_owned(), json!({"values": {"line_gap": 4}})),
            ]
        );
    }
}
