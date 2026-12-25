//! Main menu bar: File, View, Recording, Help (Python `UIManager._render_main_menu_bar`).

use dither_kernel::json;
use eframe::egui;

use super::data::{str_of, Actions, Snapshot, Specs};
use super::panels::Panel;
use super::widgets;
use super::UiState;

pub fn draw(ctx: &egui::Context, st: &mut UiState, specs: &Specs, snap: &Snapshot, acts: &mut Actions) {
    egui::TopBottomPanel::top("menu_bar").show(ctx, |ui| {
        egui::MenuBar::new().ui(ui, |ui| {
            ui.menu_button("File", |ui| file_menu(ui, st.touch, specs, acts));
            ui.menu_button("View", |ui| view_menu(ui, st, specs, snap, acts));
            ui.menu_button("Recording", |ui| recording_menu(ui, st, specs, snap, acts));
            ui.menu_button("Help", |ui| {
                if ui.button("Keyboard Shortcuts").clicked() {
                    st.set_open(Panel::Settings, true);
                }
                if ui.button("About").clicked() {
                    st.show_about = true;
                }
            });
        });
    });
}

fn file_menu(ui: &mut egui::Ui, touch: bool, specs: &Specs, acts: &mut Actions) {
    // "Load Image..." was dead in Python (it crashed on a string). Open… adds the picked files as
    // assets (`add_asset`, through crate::dropped) and loads the first, like dropping them.
    let open = ui.add_enabled(specs.has("add_asset"), egui::Button::new("Open…"));
    if open.on_hover_text("Open images, videos, shaders or audio (or drop files on the window)").clicked() {
        crate::dropped::pick_files(ui.ctx());
    }
    if ui.button("Refresh Assets").clicked() {
        acts.send("refresh_assets", json!({}));
    }
    // Phone and tablet apps have no Quit; on a web page it would only leave a dead canvas.
    if touch {
        return;
    }
    ui.separator();
    if ui.add(egui::Button::new("Quit").shortcut_text("Q")).clicked() {
        acts.send("quit", json!({}));
    }
}

fn view_menu(ui: &mut egui::Ui, st: &mut UiState, specs: &Specs, snap: &Snapshot, acts: &mut Actions) {
    if ui.add(egui::Button::new("Reset View").shortcut_text("0")).clicked() {
        acts.send("reset_view", json!({}));
    }
    // Python read a key that never existed (`show_quote`), so this could only turn quotes off.
    let mut quotes = snap.view.show_quote;
    if ui.checkbox(&mut quotes, "Show Quotes").changed() {
        acts.send("set_show_quote", json!({"visible": quotes}));
    }
    let mut menu = snap.menu_visible().unwrap_or(false);
    let r = ui.add_enabled(specs.has("menu_set_visible"), egui::Checkbox::new(&mut menu, "Overlay Menu"));
    if r.changed() {
        acts.send("menu_set_visible", json!({"visible": menu}));
    }
    r.on_disabled_hover_text("Overlay menu: not available yet");
    if st.touch {
        // The tabs open the panels, and Safari on a phone has no fullscreen for a page.
        ui.separator();
        if ui.button("Hide Interface (tap to show)").clicked() {
            acts.send("set_ui_visible", json!({"visible": false}));
        }
        return;
    }
    let mut fullscreen = snap.view.fullscreen;
    if ui.checkbox(&mut fullscreen, "Fullscreen (F11)").changed() {
        acts.send("toggle_fullscreen", json!({}));
    }
    ui.separator();
    for panel in Panel::VIEW {
        let mut open = st.is_open(panel);
        if ui.checkbox(&mut open, panel.label()).changed() {
            st.set_open(panel, open);
        }
    }
    let shader = str_of(&snap.shader, &["name"]);
    let mut shader_open = shader.is_some() && st.shader_closed_for != shader;
    let r = ui.add_enabled(shader.is_some(), egui::Checkbox::new(&mut shader_open, "Shader Controls"));
    if r.changed() {
        st.shader_closed_for = if shader_open { None } else { shader };
    }
    r.on_disabled_hover_text("Load a shader asset to see its controls");
    ui.separator();
    let mut pc = st.is_open(Panel::PanelControls);
    if ui.checkbox(&mut pc, "Panel Controls").changed() {
        st.set_open(Panel::PanelControls, pc);
    }
    if ui.add(egui::Button::new("Hide Interface").shortcut_text("F1")).clicked() {
        acts.send("set_ui_visible", json!({"visible": false}));
    }
}

fn recording_menu(ui: &mut egui::Ui, st: &mut UiState, specs: &Specs, snap: &Snapshot, acts: &mut Actions) {
    let Some(status) = snap.recording_status().filter(|_| specs.has("recording")) else {
        ui.add_enabled(false, egui::Button::new("Start Recording"));
        ui.label(egui::RichText::new("Recording: not available yet").italics().weak());
        return;
    };
    let active = status == "recording" || status == "paused";
    if !active {
        if ui.add(egui::Button::new("Start Recording").shortcut_text("F8")).clicked() {
            acts.send("recording", json!({"action": "start"}));
        }
    } else {
        if ui.add(egui::Button::new("Stop Recording").shortcut_text("F8")).clicked() {
            acts.send("recording", json!({"action": "stop"}));
        }
        let (label, action) =
            if status == "paused" { ("Resume Recording", "resume") } else { ("Pause Recording", "pause") };
        if ui.add_enabled(specs.has_action("recording", action), egui::Button::new(label).shortcut_text("F9")).clicked()
        {
            acts.send("recording", json!({"action": action}));
        }
    }
    ui.separator();
    if ui.button("Open Output Folder").clicked() {
        if specs.has_action("recording", "open_folder") {
            acts.send("recording", json!({"action": "open_folder"}));
        } else if let Err(e) = widgets::open_folder(&super::panels::recording_output_dir(snap)) {
            st.notice(e);
        }
    }
}
