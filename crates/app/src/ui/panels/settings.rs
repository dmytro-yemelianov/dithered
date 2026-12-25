//! "Settings" (Python `SettingsPanel`): where settings come from, and the keybinding editor.
//!
//! The keybindings belong to the `keymap` service. The panel draws from its `keybindings`
//! reply (refreshed by `input.rs`, which has the kernel) and changes them only through
//! `set_keybinding`, `reset_keybindings` and `save_settings`, like any other client. The
//! Python panel edited the in-memory config and could overwrite the repo's
//! `dither_config.json`; here only the `keybindings` section of `dithergl.json` is written.

use dither_kernel::{json, Value};
use eframe::egui::{self, RichText};

use super::Cx;
use crate::keymap::{fixed_use, Combo};
use crate::ui::data::find;

/// Controls that cannot be rebound (spec §2.3 and §3).
const FIXED_HELP: [(&str, &str); 8] = [
    ("W A S D, arrows", "Pan (Shift: faster, Ctrl: slower)"),
    ("-", "Zoom out (image smaller)"),
    ("=, +", "Zoom in (image larger)"),
    ("Mouse drag", "Pan"),
    ("Mouse wheel", "Zoom"),
    ("PageUp / PageDown", "Overlay menu: move the selection (while shown)"),
    ("Enter", "Overlay menu: activate the selected item (while shown)"),
    (
        "CTRL / SUPER",
        "CTRL is the Control key on every platform; SUPER is Cmd on macOS (other platforms don't report it)",
    ),
];

/// Editor state kept between passes, in egui memory.
#[derive(Clone, Debug, Default, PartialEq)]
struct Edit {
    /// Waiting for the key of a rebind.
    capture: Option<Capture>,
    /// A captured key that is already in use, waiting for "Assign anyway".
    pending: Option<Pending>,
    changed_only: bool,
    /// The last pass the panel was drawn: a rebind is dropped if the panel was closed meanwhile.
    pass: u64,
}

#[derive(Clone, Debug, PartialEq)]
struct Capture {
    action: String,
    label: String,
    /// Add the key to the action's keys (the "+" button) instead of replacing them ("Rebind").
    add: bool,
}

#[derive(Clone, Debug, PartialEq)]
struct Pending {
    action: String,
    label: String,
    keys: Vec<String>,
    combo: String,
    holders: Vec<String>,
}

fn edit_id() -> egui::Id {
    egui::Id::new("dithergl.settings.keybindings")
}

fn strings(v: &Value) -> Vec<String> {
    v.as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_owned)).collect()).unwrap_or_default()
}

fn actions(view: &Value) -> impl Iterator<Item = &Value> {
    view["actions"].as_array().into_iter().flatten()
}

/// Whether an action matches the filter: its label, id, command or one of its keys
/// (case-insensitive).
fn matches(entry: &Value, filter: &str) -> bool {
    let f = filter.trim().to_lowercase();
    if f.is_empty() {
        return true;
    }
    let text = |k: &str| entry[k].as_str().unwrap_or_default().to_lowercase();
    text("label").contains(&f)
        || text("action").contains(&f)
        || text("command").contains(&f)
        || strings(&entry["keys"]).iter().any(|k| k.to_lowercase().contains(&f))
}

enum Outcome {
    /// `set_keybinding` parameters.
    Send(Value),
    /// The key is in use: ask first.
    Confirm(Pending),
}

/// What a captured key does: the `set_keybinding` call, or a question when another action or
/// a fixed key already uses it (the service would refuse it without `force`).
fn plan(view: &Value, cap: &Capture, combo: Combo) -> Outcome {
    let text = combo.to_string();
    let mut keys = match actions(view).find(|a| a["action"] == cap.action.as_str()) {
        Some(entry) if cap.add => strings(&entry["keys"]),
        _ => Vec::new(),
    };
    if !keys.contains(&text) {
        keys.push(text.clone());
    }
    let mut holders: Vec<String> = actions(view)
        .filter(|a| a["action"] != cap.action.as_str() && strings(&a["keys"]).contains(&text))
        .map(|a| format!("'{}'", a["label"].as_str().unwrap_or_default()))
        .collect();
    if let Some(what) = fixed_use(&combo) {
        holders.push(format!("the fixed key '{what}'"));
    }
    if holders.is_empty() {
        Outcome::Send(json!({"action": cap.action, "keys": keys}))
    } else {
        Outcome::Confirm(Pending { action: cap.action.clone(), label: cap.label.clone(), keys, combo: text, holders })
    }
}

/// The first key press of this pass. While a rebind waits, no other widget sees key or text
/// events (a focused button would otherwise click on Space).
fn take_key_press(ctx: &egui::Context) -> Option<(egui::Modifiers, egui::Key)> {
    ctx.input_mut(|i| {
        let hit = i.events.iter().find_map(|e| match e {
            egui::Event::Key { key, pressed: true, repeat: false, modifiers, .. } => Some((*modifiers, *key)),
            _ => None,
        });
        i.events.retain(|e| !matches!(e, egui::Event::Key { .. } | egui::Event::Text(_)));
        hit
    })
}

fn start_capture(ctx: &egui::Context, edit: &mut Edit, action: &str, label: &str, add: bool) {
    edit.capture = Some(Capture { action: action.to_owned(), label: label.to_owned(), add });
    edit.pending = None;
    crate::input::suspend_hotkeys(ctx);
    // A focused text field would take the key.
    ctx.memory_mut(|m| {
        if let Some(id) = m.focused() {
            m.surrender_focus(id);
        }
    });
}

pub fn ui(ui: &mut egui::Ui, cx: &mut Cx) {
    let view = crate::input::keymap_view(ui.ctx());
    egui::CollapsingHeader::new("Configuration").default_open(true).show(ui, |ui| {
        ui.add(
            egui::Label::new(
                "Settings are read at startup from dithergl.json, \
                 environment variables and command-line flags (--assets, --api, --port, --token, --image).",
            )
            .wrap(),
        );
        match view.as_ref().and_then(|v| v["storage"].as_str()) {
            Some(storage) => {
                ui.add(egui::Label::new(format!("Keybindings: edited below; Save writes them to {storage}")).wrap());
            }
            None => {
                ui.label(RichText::new("Keybindings: not available").italics().weak());
            }
        }
        let v = &cx.snap.view;
        ui.label(format!("Canvas: {} x {} at scale {}", v.pixel_width, v.pixel_height, v.scale));
        if let Some([w, h]) =
            find(&cx.snap.state, &["window_size"]).and_then(|v| serde_json::from_value::<[u32; 2]>(v.clone()).ok())
        {
            ui.label(format!("Window: {w} x {h}"));
        }
    });
    egui::CollapsingHeader::new("Keybindings").default_open(true).show(ui, |ui| match view.as_deref() {
        Some(view) => keybindings(ui, cx, view),
        None => {
            ui.label(RichText::new("Not available (no keymap service)").italics().weak());
        }
    });
    egui::CollapsingHeader::new("Fixed keys").default_open(false).show(ui, |ui| {
        egui::Grid::new("fixed_keys").num_columns(2).striped(true).spacing([12.0, 2.0]).show(ui, |ui| {
            for (key, what) in FIXED_HELP {
                ui.label(RichText::new(key).monospace());
                ui.add(egui::Label::new(what).wrap());
                ui.end_row();
            }
        });
    });
}

fn keybindings(ui: &mut egui::Ui, cx: &mut Cx, view: &Value) {
    let ctx = ui.ctx().clone();
    let mut edit: Edit = ctx.data(|d| d.get_temp(edit_id())).unwrap_or_default();
    let pass = ctx.cumulative_pass_nr();
    if edit.pass + 1 < pass {
        edit.capture = None;
        edit.pending = None;
    }
    edit.pass = pass;
    let warn = ui.visuals().warn_fg_color;
    let mut sent = false;

    // A rebind waiting for its key (plain Esc cancels).
    if let Some(cap) = edit.capture.clone() {
        crate::input::suspend_hotkeys(&ctx);
        if let Some((mods, key)) = take_key_press(&ctx) {
            edit.capture = None;
            if !(key == egui::Key::Escape && mods.is_none()) {
                match plan(view, &cap, Combo::from_event(mods, key)) {
                    Outcome::Send(params) => {
                        cx.send("set_keybinding", params);
                        sent = true;
                    }
                    Outcome::Confirm(p) => edit.pending = Some(p),
                }
            }
        }
    }

    ui.horizontal(|ui| {
        ui.label("Filter:");
        ui.add(
            egui::TextEdit::singleline(&mut cx.st.kb_filter).hint_text("action, key or command").desired_width(150.0),
        );
        ui.checkbox(&mut edit.changed_only, "Changed only");
    });
    let dirty = view["dirty"].as_bool().unwrap_or(false);
    ui.horizontal(|ui| {
        let storage = view["storage"].as_str().unwrap_or("?");
        let save = if dirty { "Save*" } else { "Save" };
        if ui.button(save).on_hover_text(format!("Write the changed keybindings to {storage}")).clicked() {
            cx.send("save_settings", json!({}));
            sent = true;
        }
        if ui.button("Reset all").on_hover_text("Restore every default key (Save keeps it)").clicked() {
            cx.send("reset_keybindings", json!({}));
            edit.capture = None;
            edit.pending = None;
            sent = true;
        }
        if dirty {
            ui.colored_label(warn, "Unsaved changes");
        }
    });

    for c in view["conflicts"].as_array().into_iter().flatten() {
        let fixed = if c["fixed"].as_bool() == Some(true) { " (fixed key)" } else { "" };
        ui.colored_label(
            warn,
            format!(
                "Conflict: {} is on '{}' and '{}'{fixed}",
                c["combo"].as_str().unwrap_or_default(),
                c["label"].as_str().unwrap_or_default(),
                c["with_label"].as_str().unwrap_or_default(),
            ),
        );
    }

    // A key already in use: ask in a modal, which stays visible however far the list is
    // scrolled. The hotkeys stay off meanwhile, so Esc closes it instead of quitting.
    if let Some(p) = edit.pending.clone() {
        crate::input::suspend_hotkeys(&ctx);
        let modal = egui::Modal::new(egui::Id::new("dithergl.settings.key_in_use")).show(&ctx, |ui| {
            ui.set_max_width(340.0);
            ui.label(RichText::new("Key in use").strong());
            ui.add(egui::Label::new(format!("{} is used by {}.", p.combo, p.holders.join(", "))).wrap());
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                let use_it =
                    ui.button(format!("Use it for '{}'", p.label)).on_hover_text("Moves the key to this action");
                (use_it.clicked(), ui.button("Cancel").clicked())
            })
            .inner
        });
        let (use_it, cancel) = modal.inner;
        if use_it {
            cx.send("set_keybinding", json!({"action": p.action, "keys": p.keys, "force": true}));
            edit.pending = None;
            sent = true;
        } else if cancel || modal.should_close() {
            edit.pending = None;
        }
    }
    ui.separator();

    let filter = cx.st.kb_filter.clone();
    let shown: Vec<&Value> = actions(view)
        .filter(|e| matches(e, &filter) && (!edit.changed_only || e["modified"].as_bool() == Some(true)))
        .collect();
    if shown.is_empty() {
        ui.label(RichText::new("No matching action").italics().weak());
    }
    egui::Grid::new("keybindings").num_columns(3).striped(true).spacing([8.0, 3.0]).show(ui, |ui| {
        for entry in shown {
            sent |= row(ui, cx, &mut edit, entry);
            ui.end_row();
        }
    });

    if sent {
        // Show the service's answer on the next frame, even without further input.
        ctx.request_repaint();
    }
    ctx.data_mut(|d| d.insert_temp(edit_id(), edit));
}

/// One action: label, keys (each removable) and Rebind / + / Reset. Returns whether it sent a command.
fn row(ui: &mut egui::Ui, cx: &mut Cx, edit: &mut Edit, entry: &Value) -> bool {
    let warn = ui.visuals().warn_fg_color;
    let id = entry["action"].as_str().unwrap_or_default();
    let label = entry["label"].as_str().unwrap_or(id);
    let keys = strings(&entry["keys"]);
    let defaults = strings(&entry["default_keys"]);
    let modified = entry["modified"].as_bool().unwrap_or(false);
    let clashing: Vec<String> = entry["conflicts"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|c| c["combo"].as_str().map(str::to_owned))
        .collect();
    let mut sent = false;

    let mut text = RichText::new(if modified { format!("{label} *") } else { label.to_owned() });
    if !clashing.is_empty() {
        text = text.color(warn);
    }
    let default_text = if defaults.is_empty() { "no key".to_owned() } else { defaults.join(", ") };
    let tip = format!(
        "{id}\nRuns {} {}\nDefault: {default_text}",
        entry["command"].as_str().unwrap_or_default(),
        entry["params"]
    );
    ui.scope(|ui| {
        ui.set_width(170.0);
        ui.add(egui::Label::new(text).truncate()).on_hover_text(tip);
    });

    ui.horizontal(|ui| {
        if keys.is_empty() {
            ui.label(RichText::new("none").weak());
        }
        for (n, k) in keys.iter().enumerate() {
            let mut chip = RichText::new(k).monospace();
            if clashing.contains(k) {
                chip = chip.color(warn);
            }
            ui.label(chip);
            if ui.small_button("×").on_hover_text(format!("Remove {k}")).clicked() {
                let rest: Vec<&String> = keys.iter().enumerate().filter(|(m, _)| *m != n).map(|(_, k)| k).collect();
                cx.send("set_keybinding", json!({"action": id, "keys": rest}));
                sent = true;
            }
        }
    });

    ui.horizontal(|ui| {
        if edit.capture.as_ref().is_some_and(|c| c.action == id) {
            // The prompt stays in the row the user clicked, so nothing moves under the pointer.
            ui.label(RichText::new("press a key...").strong());
            if ui.small_button("Cancel").on_hover_text("Esc cancels too").clicked() {
                edit.capture = None;
            }
        } else {
            let ctx = ui.ctx().clone();
            if ui
                .small_button("Rebind")
                .on_hover_text("Replace the keys with the next key you press (Esc cancels)")
                .clicked()
            {
                start_capture(&ctx, edit, id, label, false);
            }
            if ui.small_button("+").on_hover_text("Add the next key you press (Esc cancels)").clicked() {
                start_capture(&ctx, edit, id, label, true);
            }
        }
        if modified && ui.small_button("Reset").on_hover_text(format!("Back to {default_text}")).clicked() {
            cx.send("reset_keybindings", json!({"action": id}));
            sent = true;
        }
    });
    sent
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::data::{Actions, Snapshot, Specs};
    use crate::ui::UiState;

    /// The real `keybindings` reply, and the kernel it came from.
    fn real_view() -> (dither_kernel::Kernel, Value) {
        let store: std::sync::Arc<dyn crate::store::AssetStore> =
            std::sync::Arc::new(crate::store::EmbeddedStore { files: &[] });
        let mut kernel = crate::build_kernel(&crate::config::Config::default(), store);
        let view = kernel.call("keybindings", json!({})).unwrap();
        (kernel, view)
    }

    /// Runs one pass of the Settings panel with `events` and returns the commands it queued.
    fn pass(ctx: &egui::Context, st: &mut UiState, events: Vec<egui::Event>) -> Actions {
        let (snap, specs) = (Snapshot::default(), Specs::default());
        let mut acts = Actions::default();
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 2000.0))),
            events,
            ..Default::default()
        };
        let _ = ctx.run(input, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let mut cx = Cx { st, specs: &specs, snap: &snap, acts: &mut acts };
                super::ui(ui, &mut cx);
            });
        });
        acts
    }

    fn press(key: egui::Key, modifiers: egui::Modifiers) -> egui::Event {
        egui::Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers }
    }

    fn edit(ctx: &egui::Context) -> Edit {
        ctx.data(|d| d.get_temp(edit_id())).unwrap_or_default()
    }

    fn begin_capture(ctx: &egui::Context, action: &str, label: &str, add: bool) {
        ctx.data_mut(|d| {
            let e: &mut Edit = d.get_temp_mut_or_default(edit_id());
            e.capture = Some(Capture { action: action.into(), label: label.into(), add });
        });
    }

    #[test]
    fn filter_matches_label_id_command_and_keys() {
        let (_, view) = real_view();
        let hits = |f: &str| actions(&view).filter(|e| matches(e, f)).map(|e| e["action"].clone()).collect::<Vec<_>>();
        assert_eq!(hits("").len(), actions(&view).count());
        assert!(hits("record").contains(&json!("recording_control:toggle")));
        assert!(hits("shift+p").contains(&json!("adaptive_palette")));
        assert!(hits("PRESET_APPLY:vhs").contains(&json!("preset_apply:VHS Tape")));
        assert!(hits("cycle_scanlines").contains(&json!("effect_toggle:scanlines")));
        assert!(hits("zzz").is_empty());
    }

    #[test]
    fn draws_without_and_with_the_keymap_and_sends_nothing() {
        let ctx = egui::Context::default();
        let mut st = UiState::default();
        assert!(pass(&ctx, &mut st, vec![]).calls.is_empty());
        let (_, view) = real_view();
        crate::input::provide_keymap_view(&ctx, 0, view);
        for _ in 0..2 {
            assert!(pass(&ctx, &mut st, vec![]).calls.is_empty());
        }
    }

    #[test]
    fn rebind_captures_the_next_key_with_modifiers() {
        let ctx = egui::Context::default();
        let mut st = UiState::default();
        let (mut kernel, view) = real_view();
        crate::input::provide_keymap_view(&ctx, 0, view);
        pass(&ctx, &mut st, vec![]);

        // Rebind replaces the keys.
        begin_capture(&ctx, "toggle_ui", "Show or hide the interface", false);
        let acts = pass(&ctx, &mut st, vec![press(egui::Key::U, egui::Modifiers::CTRL)]);
        assert_eq!(
            acts.calls,
            vec![("set_keybinding".to_string(), json!({"action": "toggle_ui", "keys": ["CTRL+U"]}))]
        );
        assert_eq!(edit(&ctx).capture, None);
        // What the panel sends is what the service accepts.
        for (method, params) in acts.calls {
            kernel.call(&method, params).unwrap();
        }
        assert_eq!(
            kernel.call("keybindings", json!({"action": "toggle_ui"})).unwrap()["actions"][0]["keys"],
            json!(["CTRL+U"])
        );

        // "+" adds to the current keys.
        begin_capture(&ctx, "quit", "Quit", true);
        let shift_alt = egui::Modifiers { shift: true, alt: true, ..Default::default() };
        let acts = pass(&ctx, &mut st, vec![press(egui::Key::X, shift_alt)]);
        assert_eq!(acts.calls[0].1, json!({"action": "quit", "keys": ["Q", "ESCAPE", "SHIFT+ALT+X"]}));
    }

    #[test]
    fn esc_cancels_and_keys_in_use_ask_first() {
        let ctx = egui::Context::default();
        let mut st = UiState::default();
        let (_, view) = real_view();
        crate::input::provide_keymap_view(&ctx, 0, view);
        pass(&ctx, &mut st, vec![]);

        begin_capture(&ctx, "toggle_ui", "Show or hide the interface", false);
        let acts = pass(&ctx, &mut st, vec![press(egui::Key::Escape, egui::Modifiers::NONE)]);
        assert!(acts.calls.is_empty());
        assert_eq!(edit(&ctx).capture, None);

        // F5 belongs to pillow, S is a fixed pan key: nothing is sent until confirmed.
        begin_capture(&ctx, "toggle_ui", "Show or hide the interface", true);
        let acts = pass(&ctx, &mut st, vec![press(egui::Key::F5, egui::Modifiers::NONE)]);
        assert!(acts.calls.is_empty());
        let pending = edit(&ctx).pending.unwrap();
        assert_eq!((pending.combo.as_str(), pending.keys.clone()), ("F5", vec!["F1".to_string(), "F5".to_string()]));
        assert_eq!(pending.holders, vec!["'Pillow distortion on/off'".to_string()]);

        begin_capture(&ctx, "toggle_ui", "Show or hide the interface", false);
        pass(&ctx, &mut st, vec![press(egui::Key::S, egui::Modifiers::CTRL)]);
        let pending = edit(&ctx).pending.unwrap();
        assert_eq!(pending.holders, vec!["the fixed key 'Pan (W A S D, arrows)'".to_string()]);
    }

    #[test]
    fn a_rebind_is_dropped_when_the_panel_was_not_drawn() {
        let ctx = egui::Context::default();
        let mut st = UiState::default();
        let (_, view) = real_view();
        crate::input::provide_keymap_view(&ctx, 0, view);
        pass(&ctx, &mut st, vec![]);
        begin_capture(&ctx, "toggle_ui", "Show or hide the interface", false);
        // Two passes without the panel (closed), then it is drawn again.
        let _ = ctx.run(egui::RawInput::default(), |_| {});
        let _ = ctx.run(egui::RawInput::default(), |_| {});
        let acts = pass(&ctx, &mut st, vec![press(egui::Key::U, egui::Modifiers::CTRL)]);
        assert!(acts.calls.is_empty());
        assert_eq!(edit(&ctx).capture, None);
    }
}
