//! `assets` service: lists assets, loads images (decoded off the frame loop) and announces
//! the current source (Python `AssetManager` + `asset_images`).
//!
//! Files the user opens (dropped on the window, picked with File > Open, or sent to `add_asset`)
//! are added to the store's `opened/` layer and then load like any other asset.
//!
//! Events in: `file.opened` {name, load} with an `Arc<OpenedFile>`, the host's zero-copy handoff
//! of a dropped or picked file (JSON can't carry the bytes cheaply); `shader.loaded` and
//! `shader.failed` {generation}, the host's answer to `source.shader`. Events out: `source.loaded`,
//! `source.shader`, `shader.uniform`, `source.video` and `audio.play` (both with an
//! `Arc<AssetBytes>` when the store has no file path for the asset, as on the web), `notice`.

use std::sync::Arc;

use dither_kernel::{json, Attachment, CommandSpec, Context, Error, Event, Service, Value};
use serde::Serialize;

use crate::store::{mime_for, opened_name, sidecar_path, AssetEntry, AssetKind, AssetStore, FileSource, OPENED_DIR};

/// A media file's bytes, attached to `source.video` and `audio.play` when there is no file path
/// (the web build plays them from a blob URL).
pub struct AssetBytes {
    pub name: String,
    pub mime: &'static str,
    pub bytes: Vec<u8>,
}

/// A file the host got from a drop or the file chooser (`file.opened` attachment).
pub struct OpenedFile {
    pub name: String,
    pub source: FileSource,
    /// Load it once added (else it is only listed).
    pub load: bool,
}

/// The active shader asset as loaded, so it can be re-sent with new inputs.
#[derive(Clone)]
struct ShaderSource {
    name: String,
    path: String,
    source: String,
}

/// A decoded still image, RGB8 rows top first. Shared zero-copy with the display and palette.
pub struct SourceImage {
    pub width: u32,
    pub height: u32,
    pub rgb: Vec<u8>,
}

impl SourceImage {
    pub fn aspect(&self) -> f32 {
        self.width as f32 / self.height.max(1) as f32
    }

    /// The test gradient shown when an image can't be loaded (`image_loader.create_test_image`):
    /// 800×600, `trunc(127 + 127·sin(…))` per channel.
    pub fn test_gradient() -> Self {
        let (w, h) = (800u32, 600u32);
        let mut rgb = Vec::with_capacity((w * h * 3) as usize);
        for y in 0..h {
            for x in 0..w {
                let (xf, yf) = (x as f64, y as f64);
                rgb.push((127.0 + 127.0 * (xf * 0.01).sin()) as u8);
                rgb.push((127.0 + 127.0 * (yf * 0.01).sin()) as u8);
                rgb.push((127.0 + 127.0 * ((xf + yf) * 0.005).sin()) as u8);
            }
        }
        Self { width: w, height: h, rgb }
    }

    /// Decodes an image file, upright (cameras store the rotation in an EXIF tag instead of
    /// turning the pixels). The content decides the format; the extension of `name` is only used
    /// for formats without a signature (TGA).
    pub fn decode(bytes: &[u8], name: &str) -> Result<Self, String> {
        use image::ImageDecoder;
        let mut reader = image::ImageReader::new(std::io::Cursor::new(bytes));
        if let Some(format) = name.rsplit_once('.').and_then(|(_, ext)| image::ImageFormat::from_extension(ext)) {
            reader.set_format(format);
        }
        let reader = reader.with_guessed_format().map_err(|e| e.to_string())?;
        let mut decoder = reader.into_decoder().map_err(|e| e.to_string())?;
        // A damaged tag must not keep the picture from opening.
        let orientation = decoder.orientation().unwrap_or(image::metadata::Orientation::NoTransforms);
        let mut img = image::DynamicImage::from_decoder(decoder).map_err(|e| e.to_string())?;
        img.apply_orientation(orientation);
        let img = img.to_rgb8();
        Ok(Self { width: img.width(), height: img.height(), rgb: img.into_raw() })
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct Current {
    pub name: String,
    pub kind: AssetKind,
    pub width: u32,
    pub height: u32,
}

/// What is shown: saved when a shader is sent to the display, in case it does not compile.
struct Shown {
    index: Option<usize>,
    current: Option<Current>,
    card: Option<Value>,
    values: serde_json::Map<String, Value>,
    shader: Option<ShaderSource>,
}

pub struct AssetService {
    store: Arc<dyn AssetStore>,
    entries: Vec<AssetEntry>,
    /// Index into `entries` of the asset shown (or loading).
    index: Option<usize>,
    pub current: Option<Current>,
    pub loading: Option<String>,
    /// Bumped when a new source is chosen, so an older image still decoding is dropped.
    generation: u64,
    /// Card (`<shader>.json`) and current control values of the active shader asset.
    pub shader_card: Option<Value>,
    pub shader_values: serde_json::Map<String, Value>,
    shader: Option<ShaderSource>,
    /// Shaders the display has not answered yet, oldest first: `generation` and what was shown
    /// before each.
    compiling: Vec<(u64, Shown)>,
    initial: Option<String>,
    rng: dither_core::rng::Rng,
}

impl AssetService {
    pub fn new(store: Arc<dyn AssetStore>, initial: Option<String>) -> Self {
        let entries = store.list();
        Self {
            store,
            entries,
            index: None,
            current: None,
            loading: None,
            generation: 0,
            shader_card: None,
            shader_values: serde_json::Map::new(),
            shader: None,
            compiling: Vec::new(),
            initial,
            rng: dither_core::rng::Rng::from_entropy(),
        }
    }

    pub fn entries(&self) -> &[AssetEntry] {
        &self.entries
    }

    fn find(&self, name: &str) -> Option<usize> {
        self.entries.iter().position(|e| e.name == name || e.path == name)
    }

    /// Re-reads the list, keeping track of the asset shown.
    fn relist(&mut self) {
        let current = self.index.and_then(|i| self.entries.get(i)).map(|e| e.path.clone());
        self.entries = self.store.list();
        self.index = current.and_then(|p| self.entries.iter().position(|e| e.path == p));
    }

    /// Adds an opened file to the store and loads it (when `load` and it is an asset; a shader
    /// card is only stored).
    fn open_file(
        &mut self,
        cx: &mut Context<'_>,
        name: &str,
        source: FileSource,
        load: bool,
    ) -> Result<Option<AssetEntry>, Error> {
        let entry = self.store.add_file(name, source).map_err(Error::invalid)?;
        self.relist();
        if let Some(e) = &entry {
            log::info!("opened {} ({:?})", e.path, e.kind);
            if load {
                let index = self.find(&e.path).ok_or_else(|| Error::failed(format!("{} is not listed", e.path)))?;
                self.start_load(cx, index)?;
            }
        } else if let Some(shader) = &self.shader {
            // The card of the active shader, which was opened first: load it again with the card.
            let card = opened_name(name).map(|n| format!("{OPENED_DIR}/{n}"));
            if card.is_some_and(|c| c == sidecar_path(&shader.path, "json")) {
                if let Some(index) = self.find(&shader.path.clone()) {
                    self.start_load(cx, index)?;
                }
            }
        }
        Ok(entry)
    }

    /// Publishes a video or audio event, with the bytes attached when there is no file path.
    fn publish_media(&self, cx: &mut Context<'_>, topic: &str, entry: &AssetEntry) {
        let file = self.store.local_path(entry);
        let data = json!({"name": entry.name, "path": entry.path, "file": file});
        if file.is_none() {
            match self.store.read(entry) {
                Ok(bytes) => {
                    let bytes = AssetBytes { name: entry.name.clone(), mime: mime_for(&entry.name), bytes };
                    cx.publish_with(topic, data, Arc::new(bytes) as Attachment);
                    return;
                }
                Err(e) => log::warn!("{}: {e}", entry.path),
            }
        }
        cx.publish(topic, data);
    }

    /// `set_shader_input`: binds an image asset to iChannel1..3 of the active shader (or unbinds
    /// it) and re-sends the shader, which the host recompiles with the card's inputs.
    fn set_shader_input(&mut self, cx: &mut Context<'_>, p: &Value) -> Result<Value, Error> {
        let active = self.current.as_ref().is_some_and(|c| c.kind == AssetKind::Shader) && self.shader_card.is_some();
        let shader = self.shader.clone().filter(|_| active);
        let shader = shader.ok_or_else(|| Error::failed("No shader asset is active"))?;
        let channel = p["channel"].as_u64().unwrap_or(1);
        let key = format!("iChannel{channel}");
        let bound = match &p["asset"] {
            Value::Null => None,
            Value::String(name) => {
                let entry = self
                    .entries
                    .iter()
                    .find(|e| e.name == *name || e.path == *name)
                    .ok_or_else(|| Error::invalid(format!("No asset named '{name}'")))?;
                if entry.kind != AssetKind::Image {
                    return Err(Error::invalid(format!("'{name}' is not an image asset")));
                }
                Some(entry.path.clone())
            }
            other => return Err(Error::invalid(format!("'asset' must be a string or null, got {other}"))),
        };
        let card = self.shader_card.get_or_insert_with(|| json!({}));
        if !card.is_object() {
            *card = json!({});
        }
        if !card["inputs"].is_object() {
            card["inputs"] = json!({});
        }
        let inputs = card["inputs"].as_object_mut().expect("inputs is an object");
        match &bound {
            Some(path) => inputs.insert(key, json!(path)),
            None => inputs.remove(&key),
        };
        let inputs = card["inputs"].clone();
        cx.publish(
            "source.shader",
            json!({"generation": self.generation, "name": shader.name, "path": shader.path, "source": shader.source, "card": card}),
        );
        // The recompiled shader starts from the card defaults: restore the values set since.
        for (name, value) in &self.shader_values {
            cx.publish("shader.uniform", json!({"name": name, "value": value}));
        }
        Ok(json!({"channel": channel, "asset": bound, "inputs": inputs}))
    }

    /// A new source replaces the one shown and any image still decoding.
    fn supersede(&mut self) -> u64 {
        self.generation += 1;
        self.loading = None;
        self.generation
    }

    /// The display's answer to `source.shader`. If the shader did not compile, the display still
    /// shows what it did before, so that becomes the current source again.
    fn shader_answered(&mut self, generation: Option<u64>, compiled: bool) {
        let Some(i) = self.compiling.iter().position(|(g, _)| Some(*g) == generation) else { return };
        if compiled {
            self.compiling.drain(..=i);
            return;
        }
        let (generation, shown) = self.compiling.remove(i);
        if let Some((_, later)) = self.compiling.get_mut(i) {
            *later = shown; // a later shader replaced this one before the answer came
            return;
        }
        if self.generation == generation {
            self.index = shown.index; // else another load has begun, which set it
        }
        self.current = shown.current;
        self.shader_card = shown.card;
        self.shader_values = shown.values;
        self.shader = shown.shader;
    }

    fn start_load(&mut self, cx: &mut Context<'_>, index: usize) -> Result<(), Error> {
        let entry = self.entries[index].clone();
        let index_before = self.index.replace(index);
        match entry.kind {
            AssetKind::Image => {
                let generation = self.supersede();
                self.loading = Some(entry.name.clone());
                let store = self.store.clone();
                cx.spawn("assets.decoded", move || {
                    let image = store.read(&entry).and_then(|b| SourceImage::decode(&b, &entry.name));
                    let (image, error) = match image {
                        Ok(img) => (img, None),
                        Err(e) => (SourceImage::test_gradient(), Some(e)),
                    };
                    let data =
                        json!({"generation": generation, "name": entry.name, "path": entry.path, "error": error});
                    Ok((data, Some(Arc::new(image) as Attachment)))
                });
                Ok(())
            }
            AssetKind::Shader => {
                let source = self.store.read(&entry).map_err(Error::failed)?;
                let source = String::from_utf8_lossy(&source).into_owned();
                let generation = self.supersede();
                let card =
                    self.store.read_sidecar(&entry, "json").ok().and_then(|b| serde_json::from_slice::<Value>(&b).ok());
                let shown = Shown {
                    index: index_before,
                    current: self.current.take(),
                    card: self.shader_card.take(),
                    values: std::mem::take(&mut self.shader_values),
                    shader: self.shader.take(),
                };
                self.compiling.push((generation, shown));
                self.current = Some(Current { name: entry.name.clone(), kind: AssetKind::Shader, width: 0, height: 0 });
                let card = card.unwrap_or(Value::Null);
                self.shader_values = card["controls"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|c| Some((c["uniform"].as_str()?.to_owned(), c.get("default")?.clone())))
                    .collect();
                self.shader_card = Some(card.clone());
                self.shader =
                    Some(ShaderSource { name: entry.name.clone(), path: entry.path.clone(), source: source.clone() });
                cx.publish(
                    "source.shader",
                    json!({"generation": generation, "name": entry.name, "path": entry.path, "source": source, "card": card}),
                );
                Ok(())
            }
            AssetKind::Video => {
                self.supersede();
                self.compiling.clear();
                self.current = Some(Current { name: entry.name.clone(), kind: AssetKind::Video, width: 0, height: 0 });
                self.publish_media(cx, "source.video", &entry);
                Ok(())
            }
            AssetKind::Audio => {
                self.publish_media(cx, "audio.play", &entry);
                Ok(())
            }
        }
    }

    /// Next/previous/random over the images (as in Python). Starts from the image shown, so the
    /// first "next" after startup moves on (Python reloaded the startup image).
    fn navigate(&mut self, cx: &mut Context<'_>, direction: &str) -> Result<(), Error> {
        let visual: Vec<usize> =
            (0..self.entries.len()).filter(|&i| self.entries[i].kind == AssetKind::Image).collect();
        if visual.is_empty() {
            return Err(Error::failed("no images to navigate"));
        }
        let pos = self.index.and_then(|i| visual.iter().position(|&v| v == i));
        let n = visual.len();
        let next = match (direction, pos) {
            ("next", Some(p)) => (p + 1) % n,
            ("prev", Some(p)) => (p + n - 1) % n,
            ("next", None) => 0,
            ("prev", None) => n - 1,
            _ => {
                let mut r = self.rng.below(n);
                if n > 1 && Some(r) == pos {
                    r = (r + 1) % n;
                }
                r
            }
        };
        self.start_load(cx, visual[next])
    }
}

impl Service for AssetService {
    fn name(&self) -> &'static str {
        "assets"
    }

    fn commands(&self) -> Vec<CommandSpec> {
        vec![
            CommandSpec::new("list_assets", "Images, videos, shaders and audio that load_asset accepts.").read_only(),
            CommandSpec::new("load_asset", "Load an image, video or shader asset by file name (see list_assets).")
                .arg("name", json!({"type": "string"})),
            CommandSpec::new("navigate_assets", "Load the next, previous or a random asset.")
                .arg("direction", json!({"type": "string", "enum": ["next", "prev", "random"]})),
            CommandSpec::new("refresh_assets", "Re-scan the asset folders."),
            CommandSpec::new(
                "shader_state",
                "The active shader asset: its card (controls, presets) and current control values.",
            )
            .read_only(),
            CommandSpec::new(
                "set_shader_uniform",
                "Set a control of the active shader asset (number, or array for vectors).",
            )
            .arg("name", json!({"type": "string"}))
            .arg("value", json!({})),
            CommandSpec::new("apply_shader_preset", "Apply a preset from the active shader's card.")
                .arg("name", json!({"type": "string"})),
            CommandSpec::new(
                "load_image_bytes",
                "Load an image from base64-encoded file bytes (drag and drop, uploads).",
            )
            .arg("name", json!({"type": "string"}))
            .arg("data", json!({"type": "string"})),
            CommandSpec::new(
                "add_asset",
                "Add a file to the assets (listed as opened/<name>) from base64-encoded bytes ('data') or, in the \
                 desktop app, a file path ('path'), then load it unless 'load' is false. Images, videos, shaders \
                 (a .json card is stored for its shader) and audio. Re-adding a name replaces the file. Replies \
                 with the new asset entry.",
            )
            .param("name", json!({"type": "string"}))
            .param("data", json!({"type": "string"}))
            .param("path", json!({"type": "string"}))
            .param("load", json!({"type": "boolean", "default": true})),
            CommandSpec::new(
                "set_shader_input",
                "Bind an image asset to iChannel1..3 of the active shader asset ('asset' null unbinds it); the \
                 shader is rebuilt with its current control values.",
            )
            .arg("channel", json!({"type": "integer", "minimum": 1, "maximum": 3}))
            .arg("asset", json!({"type": ["string", "null"]})),
        ]
    }

    fn handle(&mut self, cx: &mut Context<'_>, method: &str, p: Value) -> Result<Value, Error> {
        match method {
            "list_assets" => Ok(json!(self.entries)),
            "load_asset" => {
                let name = p["name"].as_str().unwrap_or_default();
                let index = self.find(name).ok_or_else(|| {
                    let names: Vec<&str> = self.entries.iter().map(|e| e.name.as_str()).collect();
                    Error::invalid(format!("No asset named '{name}'")).with_data(json!({"available": names}))
                })?;
                self.start_load(cx, index)?;
                Ok(Value::Null)
            }
            "navigate_assets" => {
                self.navigate(cx, p["direction"].as_str().unwrap_or("next"))?;
                Ok(Value::Null)
            }
            "shader_state" => {
                // Images that can be bound to the channels, while a shader is active.
                let images: Vec<Value> = match self.shader_card {
                    Some(_) => self
                        .entries
                        .iter()
                        .filter(|e| e.kind == AssetKind::Image)
                        .map(|e| json!({"name": e.name, "path": e.path}))
                        .collect(),
                    None => Vec::new(),
                };
                Ok(json!({
                    "name": self.current.as_ref().filter(|c| c.kind == AssetKind::Shader).map(|c| &c.name),
                    "card": self.shader_card,
                    "values": self.shader_values,
                    "images": images,
                }))
            }
            "set_shader_uniform" => {
                if self.shader_card.is_none() {
                    return Err(Error::failed("No shader asset is active"));
                }
                let name = p["name"].as_str().unwrap_or_default().to_owned();
                self.shader_values.insert(name.clone(), p["value"].clone());
                cx.publish("shader.uniform", json!({"name": name, "value": p["value"]}));
                Ok(Value::Null)
            }
            "apply_shader_preset" => {
                let name = p["name"].as_str().unwrap_or_default();
                let params = self
                    .shader_card
                    .as_ref()
                    .and_then(|c| c["presets"][name]["parameters"].as_object().cloned())
                    .ok_or_else(|| Error::invalid(format!("No shader preset '{name}'")))?;
                for (k, v) in params {
                    self.shader_values.insert(k.clone(), v.clone());
                    cx.publish("shader.uniform", json!({"name": k, "value": v}));
                }
                Ok(Value::Null)
            }
            "refresh_assets" => {
                self.relist();
                Ok(json!(self.entries.len()))
            }
            "add_asset" => {
                let path = p["path"].as_str();
                let source = match (p["data"].as_str(), path) {
                    (Some(data), None) => {
                        FileSource::Bytes(crate::base64::decode(data).map_err(Error::invalid)?.into())
                    }
                    #[cfg(not(target_arch = "wasm32"))]
                    (None, Some(path)) => FileSource::Path(path.into()),
                    #[cfg(target_arch = "wasm32")]
                    (None, Some(_)) => {
                        return Err(Error::invalid("'path' needs the desktop app; send the file as base64 'data'"))
                    }
                    _ => return Err(Error::invalid("give either 'data' (base64 file bytes) or 'path'")),
                };
                let name = match (p["name"].as_str(), path) {
                    (Some(name), _) => name.to_owned(),
                    (None, Some(path)) => crate::store::opened_name(path).unwrap_or_default(),
                    (None, None) => return Err(Error::invalid("'name' is required with 'data'")),
                };
                let entry = self.open_file(cx, &name, source, p["load"].as_bool().unwrap_or(true))?;
                Ok(json!(entry))
            }
            "set_shader_input" => self.set_shader_input(cx, &p),
            "load_image_bytes" => {
                let name = p["name"].as_str().unwrap_or("image").to_owned();
                let bytes = crate::base64::decode(p["data"].as_str().unwrap_or_default()).map_err(Error::invalid)?;
                let generation = self.supersede();
                self.loading = Some(name.clone());
                cx.spawn("assets.decoded", move || {
                    let (image, error) = match SourceImage::decode(&bytes, &name) {
                        Ok(img) => (Some(Arc::new(img) as Attachment), None),
                        Err(e) => (None, Some(e)),
                    };
                    Ok((json!({"generation": generation, "name": name, "path": Value::Null, "error": error}), image))
                });
                Ok(Value::Null)
            }
            _ => Err(Error::not_found(method.to_owned())),
        }
    }

    fn subscriptions(&self) -> Vec<&'static str> {
        vec!["file.opened", "shader.loaded", "shader.failed"]
    }

    fn on_event(&mut self, cx: &mut Context<'_>, event: &Event) {
        if event.topic == "file.opened" {
            let Some(file) = event.get::<OpenedFile>() else { return };
            if let Err(e) = self.open_file(cx, &file.name, file.source.clone(), file.load) {
                log::warn!("cannot open {}: {}", file.name, e.message);
                cx.publish(
                    "notice",
                    json!({"level": "error", "text": format!("Cannot open {}: {}", file.name, e.message)}),
                );
            }
            return;
        }
        let generation = event.data["generation"].as_u64();
        match event.topic.as_str() {
            "shader.loaded" => self.shader_answered(generation, true),
            "shader.failed" => self.shader_answered(generation, false),
            _ => {}
        }
        if event.topic != "assets.decoded" {
            return;
        }
        // A failed job (it panicked) carries no data.
        if event.error.is_none() && generation != Some(self.generation) {
            return; // something else was chosen meanwhile
        }
        self.loading = None;
        let Some(image) = event.get::<SourceImage>() else {
            // The bytes of `load_image_bytes` could not be decoded: the current source stays.
            let err = event.error.as_ref().map(|e| e.message.as_str()).or(event.data["error"].as_str());
            let err = err.unwrap_or("no image");
            log::error!("image load failed: {err}");
            cx.publish("notice", json!({"level": "error", "text": err}));
            return;
        };
        if let Some(err) = event.data["error"].as_str() {
            log::warn!(
                "Image not found or unreadable: {} ({err}); showing the test gradient instead",
                event.data["name"]
            );
        }
        let name = event.data["name"].as_str().unwrap_or_default().to_owned();
        self.current =
            Some(Current { name: name.clone(), kind: AssetKind::Image, width: image.width, height: image.height });
        self.shader_card = None;
        self.shader_values.clear();
        self.shader = None;
        self.compiling.clear();
        cx.publish_with(
            "source.loaded",
            json!({"name": name, "kind": "image", "width": image.width, "height": image.height, "aspect": image.aspect()}),
            image,
        );
    }

    fn tick(&mut self, cx: &mut Context<'_>) {
        // The initial image loads on the first frame, once every service is registered.
        if let Some(initial) = self.initial.take() {
            let index = self.find(&initial).or_else(|| self.entries.iter().position(|e| e.kind == AssetKind::Image));
            match index {
                Some(i) => {
                    let _ = self.start_load(cx, i);
                }
                None => {
                    let image = Arc::new(SourceImage::test_gradient());
                    self.current =
                        Some(Current { name: "test_image".into(), kind: AssetKind::Image, width: 800, height: 600 });
                    let data = json!({"name": "test_image", "kind": "image", "width": 800, "height": 600, "aspect": image.aspect()});
                    cx.publish_with("source.loaded", data, image);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc::Receiver;

    use dither_kernel::Kernel;

    use super::*;
    use crate::store::{EmbeddedStore, LayeredStore};

    static FILES: &[(&str, &[u8])] = &[
        ("shaders/wave.glsl", b"void mainImage(out vec4 c, in vec2 p) { c = texture(iChannel1, p); }"),
        (
            "shaders/wave.json",
            br#"{"title": "Wave", "inputs": {"iChannel2": "example.jpg"},
                 "controls": [{"uniform": "u_speed", "type": "float", "default": 1.0}]}"#,
        ),
        ("textures/example.jpg", b"jpeg"),
        ("clip.mp4", b"mp4 bytes"),
        ("song.ogg", b"ogg bytes"),
    ];

    fn kernel() -> (Kernel, Receiver<Event>) {
        let base: Arc<dyn AssetStore> = Arc::new(EmbeddedStore { files: FILES });
        let mut k = Kernel::new();
        k.register(AssetService::new(Arc::new(LayeredStore::new(base)), None));
        let rx = k.listen("*");
        (k, rx)
    }

    fn png(w: u32, h: u32) -> Vec<u8> {
        let mut out = Vec::new();
        image::RgbImage::from_pixel(w, h, image::Rgb([1, 2, 3]))
            .write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png)
            .unwrap();
        out
    }

    /// Pumps the kernel until an event with `topic` arrives.
    fn next(k: &mut Kernel, rx: &Receiver<Event>, topic: &str) -> Event {
        for i in 0..500 {
            while let Ok(e) = rx.try_recv() {
                if e.topic == topic {
                    return e;
                }
            }
            k.pump(i as f64 * 0.01);
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        panic!("no {topic} event");
    }

    fn drain(rx: &Receiver<Event>) -> Vec<Event> {
        rx.try_iter().collect()
    }

    fn paths(k: &mut Kernel) -> Vec<String> {
        let list = k.call("list_assets", json!({})).unwrap();
        list.as_array().unwrap().iter().map(|e| e["path"].as_str().unwrap().to_owned()).collect()
    }

    #[test]
    fn add_asset_adds_and_loads_base64_files() {
        let (mut k, rx) = kernel();
        let entry = k.call("add_asset", json!({"name": "pic.png", "data": crate::base64::encode(&png(4, 3))})).unwrap();
        assert_eq!(entry, json!({"name": "pic.png", "type": "image", "path": "opened/pic.png"}));
        let loaded = next(&mut k, &rx, "source.loaded");
        assert_eq!((loaded.data["name"].as_str(), loaded.data["width"].as_u64()), (Some("pic.png"), Some(4)));
        assert!(paths(&mut k).contains(&"opened/pic.png".to_owned()));
        // Re-adding replaces the file; with load false nothing is loaded.
        let n = paths(&mut k).len();
        k.call("add_asset", json!({"name": "pic.png", "data": crate::base64::encode(&png(8, 8)), "load": false}))
            .unwrap();
        assert_eq!(paths(&mut k).len(), n);
        for i in 0..20 {
            k.pump(1.0 + i as f64 * 0.01);
        }
        assert!(drain(&rx).iter().all(|e| e.topic != "source.loaded"));
        // It loads by name like any asset.
        k.call("load_asset", json!({"name": "opened/pic.png"})).unwrap();
        assert_eq!(next(&mut k, &rx, "source.loaded").data["width"], 8);
    }

    /// Two images, of which `slow.png` takes a while to read, and a shader.
    struct SlowStore;

    impl AssetStore for SlowStore {
        fn list(&self) -> Vec<AssetEntry> {
            let entry = |name: &str, kind| AssetEntry { name: name.into(), kind, path: name.into() };
            vec![
                entry("slow.png", AssetKind::Image),
                entry("fast.png", AssetKind::Image),
                entry("wave.glsl", AssetKind::Shader),
            ]
        }
        fn read(&self, entry: &AssetEntry) -> Result<Vec<u8>, String> {
            if entry.name == "slow.png" {
                std::thread::sleep(std::time::Duration::from_millis(200));
            }
            Ok(png(2, 2))
        }
        fn read_sidecar(&self, _: &AssetEntry, _: &str) -> Result<Vec<u8>, String> {
            Err("none".into())
        }
        fn read_path(&self, _: &str) -> Result<Vec<u8>, String> {
            Err("none".into())
        }
        fn local_path(&self, _: &AssetEntry) -> Option<String> {
            None
        }
    }

    /// Loads `slow.png`, then runs `then`, and returns the sources announced, in order.
    fn sources_after_slow_load(method: &str, params: Value) -> (Vec<String>, Kernel) {
        let mut k = Kernel::new();
        k.register(AssetService::new(Arc::new(SlowStore), None));
        let rx = k.listen("source.*");
        k.call("load_asset", json!({"name": "slow.png"})).unwrap();
        k.call(method, params).unwrap();
        for i in 0..50 {
            k.pump(i as f64 * 0.01);
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        (rx.try_iter().map(|e| e.data["name"].as_str().unwrap().to_owned()).collect(), k)
    }

    #[test]
    fn a_slow_older_load_does_not_replace_a_newer_source() {
        assert_eq!(sources_after_slow_load("load_asset", json!({"name": "fast.png"})).0, ["fast.png"]);
        let (names, mut k) = sources_after_slow_load("load_asset", json!({"name": "wave.glsl"}));
        assert_eq!(names, ["wave.glsl"]);
        assert_eq!(k.call("shader_state", json!({})).unwrap()["name"], "wave.glsl");
        assert_eq!(k.service::<AssetService>().unwrap().loading, None);
        let bytes = json!({"name": "drop.png", "data": crate::base64::encode(&png(3, 3))});
        assert_eq!(sources_after_slow_load("load_image_bytes", bytes).0, ["drop.png"]);
    }

    #[test]
    fn unreadable_image_bytes_are_reported_and_keep_the_source() {
        let (mut k, rx) = kernel();
        k.call("load_image_bytes", json!({"name": "bad.png", "data": "AAAA"})).unwrap();
        assert_eq!(next(&mut k, &rx, "notice").data["level"], "error");
        assert!(drain(&rx).iter().all(|e| e.topic != "source.loaded"));
        assert_eq!(k.service::<AssetService>().unwrap().loading, None);
    }

    #[test]
    fn add_asset_validates_its_input() {
        let (mut k, _rx) = kernel();
        let err = |k: &mut Kernel, p: Value| k.call("add_asset", p).unwrap_err();
        assert_eq!(err(&mut k, json!({"name": "a.png"})).code, Error::INVALID_PARAMS);
        assert!(err(&mut k, json!({"name": "a.png", "data": "x", "path": "/a.png"})).message.contains("either"));
        assert!(err(&mut k, json!({"data": "AAAA"})).message.contains("'name' is required"));
        assert!(err(&mut k, json!({"name": "a.png", "data": "!!"})).code == Error::INVALID_PARAMS);
        let e = err(&mut k, json!({"name": "a.txt", "data": "AAAA"}));
        assert!(e.message.contains("unsupported file type"), "{}", e.message);
        let e = err(&mut k, json!({"path": "/definitely/not/here.png"}));
        assert!(e.message.contains("not a file"), "{}", e.message);
        assert!(err(&mut k, json!({"name": "a.png", "data": "AAAA", "load": "yes"})).message.contains("boolean"));
    }

    #[test]
    fn add_asset_opens_a_file_by_path() {
        let dir = std::env::temp_dir().join(format!("dithergl-assets-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("disk.png");
        std::fs::write(&file, png(5, 2)).unwrap();
        let (mut k, rx) = kernel();
        let entry = k.call("add_asset", json!({"path": file.to_string_lossy()})).unwrap();
        assert_eq!(entry["path"], "opened/disk.png");
        assert_eq!(next(&mut k, &rx, "source.loaded").data["height"], 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn opened_file_events_add_and_load_or_report() {
        let (mut k, rx) = kernel();
        let file = OpenedFile { name: "drop.png".into(), source: FileSource::Bytes(png(6, 6).into()), load: true };
        k.publish_with("file.opened", json!({"name": "drop.png", "load": true}), Arc::new(file) as Attachment);
        assert_eq!(next(&mut k, &rx, "source.loaded").data["name"], "drop.png");
        let bad = OpenedFile { name: "x.doc".into(), source: FileSource::Bytes(Arc::from(&b""[..])), load: true };
        k.publish_with("file.opened", json!({}), Arc::new(bad) as Attachment);
        let notice = next(&mut k, &rx, "notice");
        assert!(notice.data["text"].as_str().unwrap().contains("Cannot open x.doc"), "{:?}", notice.data);
    }

    #[test]
    fn set_shader_input_binds_images_and_resends_the_shader() {
        let (mut k, rx) = kernel();
        let input = |ch: u64, asset: Value| json!({"channel": ch, "asset": asset});
        let e = k.call("set_shader_input", input(1, json!("example.jpg"))).unwrap_err();
        assert_eq!(e.message, "No shader asset is active");
        k.call("load_asset", json!({"name": "wave.glsl"})).unwrap();
        assert_eq!(next(&mut k, &rx, "source.shader").data["card"]["title"], "Wave");
        let state = k.call("shader_state", json!({})).unwrap();
        assert_eq!(state["images"], json!([{"name": "example.jpg", "path": "textures/example.jpg"}]));
        k.call("set_shader_uniform", json!({"name": "u_speed", "value": 2.5})).unwrap();
        drain(&rx);

        let reply = k.call("set_shader_input", input(1, json!("example.jpg"))).unwrap();
        assert_eq!(reply["asset"], "textures/example.jpg");
        let events = drain(&rx);
        let topics: Vec<&str> = events.iter().map(|e| e.topic.as_str()).collect();
        assert_eq!(topics, ["source.shader", "shader.uniform"]);
        let sent = &events[0].data;
        assert_eq!(sent["path"], "shaders/wave.glsl");
        assert!(sent["source"].as_str().unwrap().contains("iChannel1"));
        assert_eq!(sent["card"]["inputs"], json!({"iChannel1": "textures/example.jpg", "iChannel2": "example.jpg"}));
        assert_eq!(events[1].data, json!({"name": "u_speed", "value": 2.5}));
        let state = k.call("shader_state", json!({})).unwrap();
        assert_eq!(state["card"]["inputs"]["iChannel1"], "textures/example.jpg");
        assert_eq!(state["values"]["u_speed"], 2.5);

        // null unbinds; non-images, unknown names and channels outside 1..3 are refused.
        k.call("set_shader_input", input(2, Value::Null)).unwrap();
        assert_eq!(
            next(&mut k, &rx, "source.shader").data["card"]["inputs"],
            json!({"iChannel1": "textures/example.jpg"})
        );
        let err = |k: &mut Kernel, p: Value| k.call("set_shader_input", p).unwrap_err().message;
        assert!(err(&mut k, input(1, json!("clip.mp4"))).contains("not an image"));
        assert!(err(&mut k, input(1, json!("nope.png"))).contains("No asset named"));
        assert!(err(&mut k, input(4, Value::Null)).contains("<= 3"));
        assert!(err(&mut k, input(1, json!(7))).contains("string or null"));
        assert!(err(&mut k, json!({"channel": 1})).contains("Missing"));

        // An opened image can be bound too.
        k.call("add_asset", json!({"name": "tex.png", "data": crate::base64::encode(&png(2, 2)), "load": false}))
            .unwrap();
        k.call("set_shader_input", input(3, json!("tex.png"))).unwrap();
        assert_eq!(next(&mut k, &rx, "source.shader").data["card"]["inputs"]["iChannel3"], "opened/tex.png");
    }

    #[test]
    fn media_without_a_file_path_carries_its_bytes() {
        let (mut k, rx) = kernel();
        k.call("load_asset", json!({"name": "clip.mp4"})).unwrap();
        let video = next(&mut k, &rx, "source.video");
        assert!(video.data["file"].is_null());
        let bytes = video.get::<AssetBytes>().expect("bytes attached");
        assert_eq!((bytes.bytes.as_slice(), bytes.mime), (&b"mp4 bytes"[..], "video/mp4"));
        k.call("load_asset", json!({"name": "song.ogg"})).unwrap();
        let audio = next(&mut k, &rx, "audio.play");
        assert_eq!(audio.get::<AssetBytes>().unwrap().mime, "audio/ogg");
    }

    /// A 6x2 JPEG with an EXIF orientation tag.
    fn jpeg_with_orientation(orientation: u8) -> Vec<u8> {
        let mut jpeg = Vec::new();
        image::RgbImage::from_pixel(6, 2, image::Rgb([90, 90, 90]))
            .write_to(&mut std::io::Cursor::new(&mut jpeg), image::ImageFormat::Jpeg)
            .unwrap();
        let mut exif = b"Exif\0\0MM\0\x2a\0\0\0\x08\0\x01\x01\x12\0\x03\0\0\0\x01\0".to_vec();
        exif.extend([orientation, 0, 0, 0, 0, 0, 0]);
        let mut out = jpeg[..2].to_vec(); // SOI, then APP1
        out.extend([0xff, 0xe1]);
        out.extend((exif.len() as u16 + 2).to_be_bytes());
        out.extend(exif);
        out.extend(&jpeg[2..]);
        out
    }

    #[test]
    fn photos_are_turned_upright() {
        let size = |o| SourceImage::decode(&jpeg_with_orientation(o), "a.jpg").map(|i| (i.width, i.height)).unwrap();
        assert_eq!(size(1), (6, 2));
        assert_eq!(size(6), (2, 6), "taken upright, stored sideways");
    }

    #[test]
    fn every_listed_image_format_decodes() {
        for ext in crate::store::IMAGE_EXTS {
            let format = image::ImageFormat::from_extension(ext).unwrap();
            let mut bytes = Vec::new();
            image::RgbImage::from_pixel(4, 3, image::Rgb([9, 9, 9]))
                .write_to(&mut std::io::Cursor::new(&mut bytes), format)
                .unwrap();
            let img = SourceImage::decode(&bytes, &format!("Pic.{}", ext.to_uppercase()));
            assert_eq!(img.map(|i| (i.width, i.height)), Ok((4, 3)), "{ext}");
        }
    }

    #[test]
    fn a_shader_that_fails_to_compile_gives_the_previous_source_back() {
        let (mut k, rx) = kernel();
        k.call("add_asset", json!({"name": "pic.png", "data": crate::base64::encode(&png(4, 3))})).unwrap();
        next(&mut k, &rx, "source.loaded");
        k.call("load_asset", json!({"name": "wave.glsl"})).unwrap();
        let sent = next(&mut k, &rx, "source.shader");
        k.publish("shader.failed", json!({"generation": sent.data["generation"]}));
        k.pump(1.0);
        let a = k.service::<AssetService>().unwrap();
        assert_eq!(a.current.as_ref().map(|c| (c.name.as_str(), c.kind)), Some(("pic.png", AssetKind::Image)));
        assert!(a.shader_card.is_none() && a.shader_values.is_empty());
        // A shader that compiled stays, also when a later one fails.
        k.call("load_asset", json!({"name": "wave.glsl"})).unwrap();
        let sent = next(&mut k, &rx, "source.shader");
        k.publish("shader.loaded", json!({"generation": sent.data["generation"]}));
        let bad = json!({"name": "bad.glsl", "data": crate::base64::encode(b"?")});
        k.call("add_asset", bad).unwrap();
        let sent = next(&mut k, &rx, "source.shader");
        k.publish("shader.failed", json!({"generation": sent.data["generation"]}));
        k.pump(2.0);
        let state = k.call("shader_state", json!({})).unwrap();
        assert_eq!((state["name"].as_str(), state["values"]["u_speed"].as_f64()), (Some("wave.glsl"), Some(1.0)));
    }

    #[test]
    fn a_card_opened_after_its_shader_reloads_it() {
        let (mut k, rx) = kernel();
        let open = |k: &mut Kernel, name: &str, bytes: &'static [u8], load| {
            let file = OpenedFile { name: name.into(), source: FileSource::Bytes(bytes.into()), load };
            k.publish_with("file.opened", json!({}), Arc::new(file) as Attachment);
        };
        open(&mut k, "mine.glsl", b"void main() {}", true);
        assert!(next(&mut k, &rx, "source.shader").data["card"].is_null());
        open(&mut k, "other.json", b"{}", false);
        open(&mut k, "mine.json", br#"{"title": "Mine", "controls": [{"uniform": "u_a", "default": 2}]}"#, false);
        k.pump(1.0);
        let sent: Vec<Event> = drain(&rx).into_iter().filter(|e| e.topic == "source.shader").collect();
        assert_eq!(sent.len(), 1, "only its own card reloads the shader");
        assert_eq!(sent[0].data["card"]["title"], "Mine");
        assert_eq!(k.call("shader_state", json!({})).unwrap()["values"]["u_a"], 2);
    }
}
