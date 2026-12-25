//! "Recording" (Python `RecordingPanel`): status, settings for the next recording, and
//! start/stop/pause. Reads `recording_status` and `recording_settings {}` (which only reports
//! when given no parameters); writes `recording` and `recording_settings`.

use dither_kernel::{json, Value};
use eframe::egui::{self, RichText};

use super::Cx;
use crate::ui::data::{f64_of, find, i64_of, str_of, Snapshot};
use crate::ui::widgets::{self, GREEN, RED, YELLOW};

const MODE_LABELS: [(&str, &str); 2] = [("ffmpeg", "FFmpeg (Direct Video)"), ("frames", "Save Frames to Disk")];

/// The recording output folder (`demo_recordings` until the recorder reports one).
pub fn output_dir(snap: &Snapshot) -> String {
    find(&snap.recording_settings, &["output_dir"]).and_then(Value::as_str).unwrap_or("demo_recordings").to_owned()
}

/// Opens the output folder: through the recorder when it can, else directly.
pub fn open_output_folder(cx: &mut Cx) {
    if cx.specs.has_action("recording", "open_folder") {
        cx.send("recording", json!({"action": "open_folder"}));
    } else if let Err(e) = widgets::open_folder(&output_dir(cx.snap)) {
        cx.st.notice(e);
    }
}

/// Python's `str.title()` for the quality preview ("high" -> "High").
fn title_case(s: &str) -> String {
    let mut c = s.chars();
    c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default()
}

pub fn ui(ui: &mut egui::Ui, cx: &mut Cx) {
    let available = cx.specs.has("recording") && cx.specs.has("recording_status");
    if !available {
        widgets::unavailable(ui, "Recording");
    }
    ui.add_enabled_ui(available, |ui| body(ui, cx));
}

fn body(ui: &mut egui::Ui, cx: &mut Cx) {
    let rec = cx.snap.recording.clone();
    let status = cx.snap.recording_status().unwrap_or_else(|| "stopped".into());
    let active = status == "recording" || status == "paused";

    if active {
        if status == "paused" {
            ui.label(RichText::new("PAUSED").color(YELLOW).strong());
        } else {
            ui.label(RichText::new("RECORDING").color(RED).strong());
        }
        let d = f64_of(&rec, &["duration"], 0.0);
        let total = d + f64_of(&rec, &["remaining"], 0.0);
        ui.label(format!("Duration: {d:.1}s / {total:.1}s"));
        ui.label(format!("Frames: {}", i64_of(&rec, &["frame_count", "frames"], 0)));
        let p = if total > 0.0 { (d / total) as f32 } else { 0.0 };
        ui.add(egui::ProgressBar::new(p).text(format!("{:.1}%", p * 100.0)));
    } else {
        ui.label("Ready to record");
        if find(&rec, &["saving"]).and_then(Value::as_bool) == Some(true) {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label("Saving the last recording...");
            });
        }
        if let Some(out) = str_of(&rec, &["last_output"]) {
            ui.add(egui::Label::new(RichText::new(format!("Last: {out}")).weak()).wrap());
        }
    }
    if let Some(err) = str_of(&rec, &["error"]) {
        ui.add(egui::Label::new(RichText::new(format!("Error: {err}")).color(RED)).wrap());
    }

    if !active {
        ui.separator();
        settings(ui, cx);
        ui.separator();
        let (w, h) = (ui.available_width(), ui.spacing().interact_size.y.max(22.0));
        if ui.add_sized([w, h], egui::Button::new("Start Recording")).clicked() {
            cx.send("recording", json!({"action": "start"}));
        }
        ui.label(RichText::new("Tip: F8 starts and stops recording, F9 pauses").weak());
    } else {
        let (w, h) = (ui.available_width(), ui.spacing().interact_size.y.max(22.0));
        if ui.add_sized([w, h], egui::Button::new("Stop Recording")).clicked() {
            cx.send("recording", json!({"action": "stop"}));
        }
        let (label, action) = if status == "paused" { ("Resume", "resume") } else { ("Pause", "pause") };
        if ui
            .add_enabled(cx.specs.has_action("recording", action), egui::Button::new(label).min_size([w, 22.0].into()))
            .clicked()
        {
            cx.send("recording", json!({"action": action}));
        }
    }

    ui.separator();
    ui.label(format!("Output: {}/", output_dir(cx.snap)));
    if ui.button("Open Output Folder").clicked() {
        open_output_folder(cx);
    }
}

fn settings(ui: &mut egui::Ui, cx: &mut Cx) {
    let info = cx.snap.recording_settings.clone();
    let set = info.get("settings").cloned().unwrap_or_default();
    let specs = cx.specs;
    let can = |p: &str| specs.has_param("recording_settings", p);

    // Quality: preset names from the recorder ("Low (Small File)", ...).
    let presets: Vec<(String, String)> = info["quality_presets"]
        .as_array()
        .map(|a| a.iter().filter_map(|p| Some((str_of(p, &["key"])?, str_of(p, &["name"])?))).collect())
        .unwrap_or_else(|| {
            cx.specs.choices("recording_settings", "quality").into_iter().map(|k| (k.clone(), title_case(&k))).collect()
        });
    let quality = str_of(&set, &["quality"]).unwrap_or_else(|| "high".into());
    ui.add_enabled_ui(can("quality"), |ui| {
        egui::ComboBox::new("rec_quality", "Quality").selected_text(title_case(&quality)).show_ui(ui, |ui| {
            for (key, name) in &presets {
                if ui.selectable_label(*key == quality, name).clicked() && *key != quality {
                    cx.send("recording_settings", json!({"quality": key}));
                }
            }
        });
    });

    let mut formats: Vec<String> = info["formats"]
        .as_array()
        .map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_owned)).collect())
        .unwrap_or_default();
    if formats.is_empty() {
        formats = cx.specs.choices("recording_settings", "format");
    }
    let format = str_of(&set, &["format"]).unwrap_or_else(|| "mp4".into());
    ui.add_enabled_ui(can("format"), |ui| {
        egui::ComboBox::new("rec_format", "Format").selected_text(format.to_uppercase()).show_ui(ui, |ui| {
            for f in &formats {
                if ui.selectable_label(*f == format, f.to_uppercase()).clicked() && *f != format {
                    cx.send("recording_settings", json!({"format": f}));
                }
            }
        });
    });

    let mode = str_of(&set, &["recording_mode"]).unwrap_or_else(|| "ffmpeg".into());
    let label = |m: &str| MODE_LABELS.iter().find(|(k, _)| *k == m).map_or(m.to_owned(), |(_, l)| l.to_string());
    ui.add_enabled_ui(can("recording_mode"), |ui| {
        egui::ComboBox::new("rec_mode", "Recording Mode").selected_text(label(&mode)).show_ui(ui, |ui| {
            for (key, _) in MODE_LABELS {
                if ui.selectable_label(key == mode, label(key)).clicked() && key != mode {
                    cx.send("recording_settings", json!({"recording_mode": key}));
                }
            }
        });
    });
    if mode == "frames" {
        ui.label(RichText::new("[DISK] Frames saved to disk").color(YELLOW));
        ui.label("Individual frames saved as PNG files.");
        ui.label("Use for debugging or custom processing.");
    } else {
        ui.label(RichText::new("[OK] Direct video encoding (recommended)").color(GREEN));
        ui.label("Pipes frames directly to FFmpeg for efficient");
        ui.label("video creation without saving to disk.");
    }

    ui.separator();
    let mut fps = i64_of(&set, &["fps"], 30);
    if ui.add_enabled(can("fps"), egui::Slider::new(&mut fps, 10..=60).text("FPS")).changed() {
        cx.send("recording_settings", json!({"fps": fps}));
    }
    let mut max = i64_of(&set, &["max_duration"], 60);
    if ui.add_enabled(can("max_duration"), egui::Slider::new(&mut max, 5..=300).text("Max Duration (s)")).changed() {
        cx.send("recording_settings", json!({"max_duration": max}));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn output_dir_defaults_and_reads_settings() {
        let mut s = Snapshot::default();
        assert_eq!(output_dir(&s), "demo_recordings");
        s.recording_settings = json!({"settings": {"output_dir": "out"}});
        assert_eq!(output_dir(&s), "out");
        assert_eq!(title_case("ultra"), "Ultra");
    }
}
