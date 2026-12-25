//! "Presets" (Python `PresetPanel`): presets by category, plus the ones Python never listed.

use dither_kernel::{json, Value};
use eframe::egui;

use super::Cx;
use crate::ui::data::str_of;
use crate::ui::widgets;

pub const CATEGORIES: [(&str, &[&str]); 5] = [
    ("Classic Displays", &["Classic CRT TV", "Old Computer Monitor", "Arcade Machine", "Vintage Computer"]),
    ("Video/Film", &["VHS Tape", "Security Camera", "Film Projection", "Home Video", "Damaged Film", "News Broadcast"]),
    ("Gaming/Entertainment", &["Retro Gaming", "Drive-In Theater", "Professional Monitor", "Retro Future"]),
    ("Specialized/Artistic", &["Oscilloscope", "Surveillance Monitor", "Analog Glitch", "Micro Display"]),
    ("Damaged/Poor Signal", &["Broken TV", "Bad Reception", "Portable TV"]),
];

/// Presets the service lists that no category above contains (Python left these reachable
/// only through the API), excluding "Clean" (it has its own button).
pub fn uncategorised(listed: &[String]) -> Vec<String> {
    listed
        .iter()
        .filter(|n| n.as_str() != "Clean" && !CATEGORIES.iter().any(|(_, names)| names.contains(&n.as_str())))
        .cloned()
        .collect()
}

pub fn ui(ui: &mut egui::Ui, cx: &mut Cx) {
    let available = cx.specs.has("apply_preset");
    if !available {
        widgets::unavailable(ui, "Presets");
    }
    let listed: Vec<(String, String)> = cx
        .snap
        .presets
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|p| match p {
                    Value::String(s) => Some((s.clone(), String::new())),
                    other => Some((str_of(other, &["name"])?, str_of(other, &["description"]).unwrap_or_default())),
                })
                .collect()
        })
        .unwrap_or_default();
    let hotkey = |name: &str| -> Option<String> {
        cx.snap.presets.as_array()?.iter().find(|p| p["name"] == name).and_then(|p| str_of(p, &["hotkey"]))
    };
    let current = str_of(&cx.snap.state, &["preset", "current_preset"]).unwrap_or_default();
    ui.add_enabled_ui(available, |ui| {
        ui.horizontal(|ui| {
            ui.label(format!("Current: {current}"));
            if ui.button("Reset to Clean").clicked() {
                cx.send("apply_preset", json!({"name": "Clean"}));
            }
        });
        // Only offer what the service knows (all of them while the list is not available).
        let known = |name: &str| listed.is_empty() || listed.iter().any(|(n, _)| n == name);
        let names: Vec<String> = listed.iter().map(|(n, _)| n.clone()).collect();
        let other = uncategorised(&names);
        let groups = CATEGORIES
            .iter()
            .map(|(cat, names)| (*cat, names.iter().map(|s| s.to_string()).collect::<Vec<_>>()))
            .chain((!other.is_empty()).then_some(("Other", other)));
        for (category, names) in groups {
            ui.separator();
            ui.label(format!("{category}:"));
            ui.horizontal_wrapped(|ui| {
                for name in names.iter().filter(|n| known(n)) {
                    let selected = *name == current;
                    let mut r = ui.add(egui::Button::selectable(selected, name.as_str()));
                    if let Some(key) = hotkey(name) {
                        r = r.on_hover_text(key);
                    }
                    if r.clicked() {
                        cx.send("apply_preset", json!({"name": name}));
                    }
                }
            });
        }
        if let Some((_, desc)) = listed.iter().find(|(n, d)| *n == current && !d.is_empty()) {
            ui.separator();
            ui.add(egui::Label::new(format!("Description: {desc}")).wrap());
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uncategorised_presets_get_their_own_group() {
        let listed: Vec<String> = ["Clean", "Classic CRT TV", "Newspaper Print", "Retro Mac", "VHS Tape"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        assert_eq!(uncategorised(&listed), vec!["Newspaper Print", "Retro Mac"]);
    }

    #[test]
    fn categories_match_the_python_panel() {
        let total: usize = CATEGORIES.iter().map(|(_, n)| n.len()).sum();
        assert_eq!(total, 21);
        // Every categorised name is a bundled preset.
        let all = dither_core::presets::names();
        for (_, names) in CATEGORIES {
            for n in names {
                assert!(all.contains(n), "{n} is not a preset");
            }
        }
    }
}
