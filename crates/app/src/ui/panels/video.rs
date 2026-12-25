//! "Video Controls" (Python `render_video_controls_panel`): timeline, transport, loop and speed
//! of the playing video, plus the music track. Python read a state key that was never set, so
//! every value was a placeholder; this reads `video_status` and `audio_status`.

use dither_kernel::{json, Value};
use eframe::egui::{self, RichText};

use super::{Cx, Panel};
use crate::ui::data::{basename, bool_of, f64_of, i64_of, str_of};
use crate::ui::widgets::{self, slider_on_release, RED};

pub fn window(ctx: &egui::Context, cx: &mut Cx) {
    if !cx.st.is_open(Panel::VideoControls) {
        return;
    }
    let (pos, size) = Panel::VideoControls.default_rect(ctx.content_rect());
    // Python: bg alpha 0.85.
    let frame = super::panel_frame(ctx, egui::Color32::from_rgba_premultiplied(22, 22, 22, 217));
    let mut open = true;
    egui::Window::new(Panel::VideoControls.title())
        .open(&mut open)
        .default_pos(pos)
        .default_size(size)
        .collapsible(false)
        .vscroll(true)
        .frame(frame)
        .show(ctx, |ui| self::ui(ui, cx));
    if !open {
        cx.st.set_open(Panel::VideoControls, false);
    }
}

pub fn ui(ui: &mut egui::Ui, cx: &mut Cx) {
    video(ui, cx);
    audio(ui, cx);
}

fn video(ui: &mut egui::Ui, cx: &mut Cx) {
    let available = cx.specs.has("video_control") && cx.specs.has("video_status");
    if !available {
        widgets::unavailable(ui, "Video");
    }
    let v = cx.snap.video.clone();
    let active = available && bool_of(&v, &["active"], str_of(&v, &["name", "filename"]).is_some());
    let name = str_of(&v, &["name", "filename", "file", "path"]);
    ui.horizontal(|ui| {
        match (&name, str_of(&v, &["loading"])) {
            (_, Some(loading)) => {
                ui.spinner();
                ui.label(format!("Loading {}...", basename(&loading)));
            }
            (Some(n), None) if active => {
                ui.label(format!("Video: {}", basename(n)));
            }
            _ => {
                ui.label("No video loaded (pick one in the Assets panel)");
            }
        }
        let fps = f64_of(&v, &["fps"], 0.0);
        if active && fps > 0.0 {
            ui.label(format!("FPS: {fps:.1}"));
        }
    });

    ui.add_enabled_ui(active, |ui| {
        ui.separator();
        ui.label("Timeline:");
        let duration = f64_of(&v, &["duration"], 0.0);
        let time = f64_of(&v, &["time"], {
            let fps = f64_of(&v, &["fps"], 0.0);
            if fps > 0.0 {
                i64_of(&v, &["frame", "current_frame"], 0) as f64 / fps
            } else {
                0.0
            }
        });
        let progress = if duration > 0.0 { (time / duration).clamp(0.0, 1.0) } else { 0.0 };
        ui.add(egui::ProgressBar::new(progress as f32));
        ui.horizontal(|ui| {
            let seekable = duration > 0.0 && cx.specs.has_action("video_control", "seek");
            ui.add_enabled_ui(seekable, |ui| {
                // Seek when the drag ends, not on every tick (each seek restarts the decoder).
                if let Some(p) =
                    slider_on_release(ui, &mut cx.st.drag, "video_seek", progress * 1000.0, 0.0..=1000.0, "")
                {
                    cx.acts.send("video_control", json!({"action": "seek", "time": p / 1000.0 * duration}));
                }
            });
            ui.label(format!("{time:.1}s / {duration:.1}s"));
        });

        ui.separator();
        let playing = bool_of(&v, &["playing", "is_playing"], false);
        ui.horizontal(|ui| {
            let mut button = |ui: &mut egui::Ui, label: &str, action: &str| {
                if ui.add_enabled(cx.specs.has_action("video_control", action), egui::Button::new(label)).clicked() {
                    cx.acts.send("video_control", json!({"action": action}));
                }
            };
            button(ui, "Stop", "stop");
            if playing {
                button(ui, "Pause", "pause");
            } else {
                button(ui, "Play", "play");
            }
            button(ui, "Restart", "restart");
            // Python always read "looping" as true, so its checkbox could only turn looping off.
            let mut looping = bool_of(&v, &["loop", "is_looping"], true);
            if ui.checkbox(&mut looping, "Loop").changed() {
                cx.acts.send("video_control", json!({"action": "toggle_loop"}));
            }
        });

        ui.separator();
        let (lo, hi) = cx.specs.bounds("video_control", "speed");
        let mut speed = f64_of(&v, &["speed", "playback_speed"], 1.0);
        let slider = egui::Slider::new(&mut speed, lo.unwrap_or(0.1)..=hi.unwrap_or(4.0))
            .fixed_decimals(1)
            .suffix("x")
            .text("Speed");
        if ui.add_enabled(cx.specs.has_action("video_control", "speed"), slider).changed() {
            cx.acts.send("video_control", json!({"action": "speed", "speed": speed}));
        }
    });
}

fn audio(ui: &mut egui::Ui, cx: &mut Cx) {
    if !cx.specs.has("audio_status") {
        return;
    }
    let a: Value = cx.snap.audio.clone();
    ui.separator();
    let name = str_of(&a, &["name", "track"]);
    ui.label(format!("Music: {}", name.as_deref().map(basename).unwrap_or("(none)")));
    if let Some(err) = str_of(&a, &["error"]) {
        ui.add(egui::Label::new(RichText::new(err).color(RED)).wrap());
    }
    let playing = bool_of(&a, &["playing"], false) && !bool_of(&a, &["paused"], false);
    ui.horizontal(|ui| {
        let can = |action: &str| cx.specs.has_action("audio_control", action);
        let mut send = None;
        if ui
            .add_enabled(can("toggle") && name.is_some(), egui::Button::new(if playing { "Pause" } else { "Play" }))
            .clicked()
        {
            send = Some("toggle");
        }
        if ui.add_enabled(can("stop") && name.is_some(), egui::Button::new("Stop")).clicked() {
            send = Some("stop");
        }
        let mut looping = bool_of(&a, &["loop"], false);
        if ui.add_enabled(can("toggle_loop"), egui::Checkbox::new(&mut looping, "Loop")).changed() {
            send = Some("toggle_loop");
        }
        if let Some(action) = send {
            cx.acts.send("audio_control", json!({"action": action}));
        }
        let pos = f64_of(&a, &["position"], 0.0);
        if let Some(d) = a.get("duration").and_then(Value::as_f64) {
            ui.label(format!("{pos:.0}s / {d:.0}s"));
        }
    });
    let mut vol = f64_of(&a, &["volume"], 1.0);
    if ui
        .add_enabled(
            cx.specs.has("set_volume"),
            egui::Slider::new(&mut vol, 0.0..=1.0).fixed_decimals(2).text("Volume"),
        )
        .changed()
    {
        cx.acts.send("set_volume", json!({"volume": vol}));
    }
}
