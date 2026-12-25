//! "Assets" (Python `AssetBrowserPanel`): asset folder, navigation and per-type file lists.

use std::collections::BTreeMap;

use dither_kernel::{json, Value};
use eframe::egui::{self, RichText};

use super::Cx;
use crate::ui::data::{str_of, Snapshot};
use crate::ui::widgets::{self, FOLDER_BLUE, GREEN, RED};

/// One `list_assets` entry.
#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    pub name: String,
    pub kind: String,
    pub path: String,
}

pub fn entries(list: &Value) -> Vec<Entry> {
    list.as_array()
        .into_iter()
        .flatten()
        .filter_map(|e| {
            let name = str_of(e, &["name"])?;
            let path = str_of(e, &["path", "relative_path"]).unwrap_or_else(|| name.clone());
            Some(Entry { kind: str_of(e, &["type", "kind"]).unwrap_or_default(), name, path })
        })
        .collect()
}

/// Files per extension, e.g. `{".jpg": 3}` (Python "File types").
pub fn by_extension(entries: &[Entry]) -> BTreeMap<String, usize> {
    let mut out = BTreeMap::new();
    for e in entries {
        let ext = e.name.rsplit_once('.').map(|(_, x)| format!(".{}", x.to_lowercase())).unwrap_or_default();
        *out.entry(ext).or_insert(0) += 1;
    }
    out
}

/// The asset shown now (file name), from `get_state`.
pub fn current_name(snap: &Snapshot) -> Option<String> {
    str_of(&snap.state, &["image"]).or_else(|| snap.state.get("source").and_then(|s| str_of(s, &["name"])))
}

/// The asset folder: from `get_state` when the service reports it, else the configured root.
fn asset_root(cx: &mut Cx) -> String {
    if let Some(root) = str_of(&cx.snap.state, &["assets_root", "assets_dir", "asset_root"]) {
        return root;
    }
    cx.st.asset_root.get_or_insert_with(default_root).clone()
}

#[cfg(not(target_arch = "wasm32"))]
fn default_root() -> String {
    let args: Vec<String> = std::env::args().skip(1).collect();
    crate::config::Config::load(&args).assets_root().display().to_string()
}

#[cfg(target_arch = "wasm32")]
fn default_root() -> String {
    "assets (bundled)".into()
}

pub fn ui(ui: &mut egui::Ui, cx: &mut Cx) {
    let root = asset_root(cx);
    ui.label("Asset Folders:");
    ui.horizontal(|ui| {
        ui.label("  •");
        ui.label(RichText::new(&root).color(FOLDER_BLUE));
    });
    ui.separator();
    ui.horizontal(|ui| {
        if ui.button("Reload Assets").clicked() {
            cx.send("refresh_assets", json!({}));
        }
        if ui.button("Open Folder").clicked() {
            if let Err(e) = widgets::open_folder(&root) {
                cx.st.notice(e);
            }
        }
    });

    ui.separator();
    let current = current_name(cx.snap);
    ui.label(format!("Current: {}", current.as_deref().unwrap_or("(none)")));
    if let Some(loading) = str_of(&cx.snap.state, &["loading"]) {
        ui.horizontal(|ui| {
            ui.spinner();
            ui.label(format!("Loading {loading}..."));
        });
    }

    ui.separator();
    ui.horizontal(|ui| {
        for (label, dir) in [("< Previous (B)", "prev"), ("Next > (N)", "next"), ("Random (M)", "random")] {
            if ui.button(label).clicked() {
                cx.send("navigate_assets", json!({"direction": dir}));
            }
        }
    });

    let list = entries(&cx.snap.assets);
    ui.separator();
    if list.is_empty() {
        ui.label(RichText::new("No assets found").color(RED));
        ui.label("Make sure assets are in the folders above");
        ui.label("Click 'Reload Assets' to refresh");
    } else {
        ui.label(format!("Assets found: {}", list.len()));
        ui.label("File types:");
        for (ext, n) in by_extension(&list) {
            ui.label(format!("  {ext}: {n} files"));
        }
    }

    for (title, kind) in [("Images", "image"), ("Videos", "video"), ("Shaders", "shader"), ("Audio", "audio")] {
        let files: Vec<&Entry> = list.iter().filter(|e| e.kind == kind).collect();
        if files.is_empty() && kind == "audio" {
            continue;
        }
        egui::CollapsingHeader::new(format!("{title} ({})", files.len())).id_salt(("assets", kind)).show(ui, |ui| {
            egui::Frame::group(ui.style()).show(ui, |ui| {
                egui::ScrollArea::vertical()
                    .id_salt(("assets_list", kind))
                    .max_height(120.0)
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        for e in files {
                            let is_current = current.as_deref() == Some(e.name.as_str());
                            let text =
                                if is_current { RichText::new(&e.name).color(GREEN) } else { RichText::new(&e.name) };
                            let r = ui
                                .add(egui::Button::selectable(is_current, text))
                                .on_hover_text(format!("Path: {}", e.path));
                            if r.clicked() {
                                cx.send("load_asset", json!({"name": e.path}));
                            }
                        }
                    });
            });
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn entries_and_extension_counts() {
        let list = json!([
            {"name": "a.JPG", "type": "image", "path": "a.JPG"},
            {"name": "b.jpg", "type": "image", "path": "sub/b.jpg"},
            {"name": "c.glsl", "type": "shader", "path": "shaders/c.glsl"},
            {"bogus": 1}
        ]);
        let e = entries(&list);
        assert_eq!(e.len(), 3);
        assert_eq!(e[1].path, "sub/b.jpg");
        let counts = by_extension(&e);
        assert_eq!(counts.get(".jpg"), Some(&2));
        assert_eq!(counts.get(".glsl"), Some(&1));
    }
}
