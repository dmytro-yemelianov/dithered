//! Opening files: files dropped on the window, and files picked with File > Open (the platform's
//! file dialog on the desktop, the browser's file chooser on the web).
//!
//! Each file is added to the asset store's `opened/` layer and the first asset among them is
//! loaded, like `load_asset`. A file with a path (desktop) goes through the `add_asset` command; a
//! file that only has bytes (the browser) is handed to the assets service as a `file.opened` event
//! with the bytes attached, so they are never copied into JSON.

use std::sync::Arc;

use dither_kernel::{json, Attachment, Kernel};
use eframe::egui;

use crate::host::Host;
use crate::services::assets::OpenedFile;
use crate::store::{AssetKind, FileSource, AUDIO_EXTS, IMAGE_EXTS, SHADER_EXTS, VIDEO_EXTS};

/// Called once per frame by the host.
pub fn handle(host: &mut Host, ctx: &egui::Context) {
    let mut files = ctx.input(|i| i.raw.dropped_files.clone());
    files.extend(take_picked());
    if files.is_empty() {
        return;
    }
    for error in open(&mut host.kernel, files) {
        log::warn!("{error}");
        host.ui.notice(error);
    }
}

/// Extensions the file chooser offers: every asset type, plus `.json` shader cards.
pub fn openable_extensions() -> Vec<&'static str> {
    IMAGE_EXTS.iter().chain(VIDEO_EXTS).chain(SHADER_EXTS).chain(AUDIO_EXTS).chain(&["json"]).copied().collect()
}

fn file_name(file: &egui::DroppedFile) -> String {
    if !file.name.is_empty() {
        return file.name.clone();
    }
    let from_path = file.path.as_ref().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned());
    from_path.unwrap_or_default()
}

/// Adds `files` as opened assets and loads the first one that is an asset. Returns the errors
/// of path-based files (errors of byte files come back from the service as notices).
pub fn open(kernel: &mut Kernel, files: Vec<egui::DroppedFile>) -> Vec<String> {
    let mut errors = Vec::new();
    let mut load_next = true;
    for file in files {
        let name = file_name(&file);
        let is_asset = name.rsplit_once('.').and_then(|(_, ext)| AssetKind::from_ext(ext)).is_some();
        let load = load_next && is_asset;
        if let Some(bytes) = file.bytes {
            log::info!("opening {name} ({} bytes)", bytes.len());
            let opened = OpenedFile { name: name.clone(), source: FileSource::Bytes(bytes), load };
            kernel.publish_with("file.opened", json!({"name": name, "load": load}), Arc::new(opened) as Attachment);
            load_next &= !load;
            continue;
        }
        let Some(path) = file.path else { continue };
        log::info!("opening {}", path.display());
        match kernel.call("add_asset", json!({"name": name, "path": path.to_string_lossy(), "load": load})) {
            Ok(_) => load_next &= !load,
            Err(e) => errors.push(format!("Cannot open {name}: {}", e.message)),
        }
    }
    errors
}

/// Files picked in the native dialog, waiting for the next [`handle`].
#[cfg(not(target_arch = "wasm32"))]
static PICKED: std::sync::Mutex<Vec<egui::DroppedFile>> = std::sync::Mutex::new(Vec::new());

/// File > Open. Native: the platform's file dialog (modal). Web: the browser's file chooser,
/// whose files are read asynchronously. Either way the files arrive through [`handle`].
#[cfg(not(target_arch = "wasm32"))]
pub fn pick_files(ctx: &egui::Context) {
    let picked = rfd::FileDialog::new()
        .set_title("Open")
        .add_filter("Images, videos, shaders and audio", &openable_extensions())
        .pick_files();
    let Some(paths) = picked else { return };
    let mut queue = PICKED.lock().unwrap_or_else(|e| e.into_inner());
    queue.extend(paths.into_iter().map(|p| egui::DroppedFile { path: Some(p), ..Default::default() }));
    ctx.request_repaint();
}

#[cfg(target_arch = "wasm32")]
pub fn pick_files(_ctx: &egui::Context) {
    let accept: Vec<String> = openable_extensions().iter().map(|e| format!(".{e}")).collect();
    if let Err(e) = crate::web::pick_files(&accept.join(",")) {
        log::error!("file chooser: {}", crate::web::media::js_error(e));
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn take_picked() -> Vec<egui::DroppedFile> {
    std::mem::take(&mut *PICKED.lock().unwrap_or_else(|e| e.into_inner()))
}

#[cfg(target_arch = "wasm32")]
fn take_picked() -> Vec<egui::DroppedFile> {
    crate::web::take_picked_files()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::assets::AssetService;
    use crate::store::{AssetStore, EmbeddedStore, LayeredStore};

    fn kernel() -> (Kernel, std::sync::mpsc::Receiver<dither_kernel::Event>) {
        let base: Arc<dyn AssetStore> = Arc::new(EmbeddedStore { files: &[] });
        let store: Arc<dyn AssetStore> = Arc::new(LayeredStore::new(base));
        let mut k = Kernel::new();
        k.register(AssetService::new(store, None));
        let rx = k.listen("source.loaded");
        (k, rx)
    }

    fn png(w: u32, h: u32) -> Vec<u8> {
        let mut out = Vec::new();
        image::RgbImage::from_pixel(w, h, image::Rgb([200, 10, 10]))
            .write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png)
            .unwrap();
        out
    }

    /// Pumps until an image is shown; returns its (name, width, height).
    fn shown(k: &mut Kernel, rx: &std::sync::mpsc::Receiver<dither_kernel::Event>) -> (String, u64, u64) {
        for i in 0..500 {
            k.pump(i as f64 * 0.01);
            if let Ok(e) = rx.try_recv() {
                let d = e.data;
                return (
                    d["name"].as_str().unwrap().to_owned(),
                    d["width"].as_u64().unwrap(),
                    d["height"].as_u64().unwrap(),
                );
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        panic!("no image was loaded");
    }

    fn listed(k: &mut Kernel) -> Vec<String> {
        let list = k.call("list_assets", json!({})).unwrap();
        list.as_array().unwrap().iter().map(|e| e["path"].as_str().unwrap().to_owned()).collect()
    }

    #[test]
    fn dropped_bytes_are_added_and_the_first_asset_loads() {
        let (mut k, rx) = kernel();
        let files = vec![
            egui::DroppedFile { name: "card.json".into(), bytes: Some(Arc::from(&b"{}"[..])), ..Default::default() },
            egui::DroppedFile { name: "first.png".into(), bytes: Some(Arc::from(png(3, 2))), ..Default::default() },
            egui::DroppedFile { name: "second.png".into(), bytes: Some(Arc::from(png(5, 4))), ..Default::default() },
        ];
        assert!(open(&mut k, files).is_empty());
        assert_eq!(shown(&mut k, &rx), ("first.png".into(), 3, 2));
        assert_eq!(listed(&mut k), ["opened/first.png", "opened/second.png"]);
    }

    #[test]
    fn dropped_paths_go_through_add_asset() {
        let dir = std::env::temp_dir().join(format!("dithergl-drop-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("photo.png");
        std::fs::write(&file, png(7, 6)).unwrap();
        let (mut k, rx) = kernel();
        let notes = dir.join("notes.txt");
        std::fs::write(&notes, b"x").unwrap();
        let files = vec![
            egui::DroppedFile { path: Some(notes), ..Default::default() },
            egui::DroppedFile { path: Some(file), ..Default::default() },
        ];
        let errors = open(&mut k, files);
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert!(errors[0].contains("notes.txt") && errors[0].contains("unsupported file type"), "{errors:?}");
        assert_eq!(shown(&mut k, &rx), ("photo.png".into(), 7, 6));
        assert_eq!(listed(&mut k), ["opened/photo.png"]);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
