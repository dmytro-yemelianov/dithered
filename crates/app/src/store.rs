//! Where assets come from: a folder on native, bundled bytes on the web, plus files the user
//! opened (dropped on the window, picked with File > Open, or sent through `add_asset`), which a
//! [`LayeredStore`] keeps on top of either.

use std::sync::{Arc, RwLock};

use serde::Serialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum AssetKind {
    Image,
    Video,
    Shader,
    Audio,
}

/// Extensions per kind (Python `config.assets.supported_*_formats`). Every listed video goes to
/// ffmpeg (Python sent `.wmv .m4v .mpg .mpeg` down the image path). Tracker formats
/// (`.mod .xm .s3m .it`) and `.m4a` are not listed: the pure-Rust audio decoder can't play them.
pub const IMAGE_EXTS: &[&str] = &["jpg", "jpeg", "png", "bmp", "tiff", "tga", "webp", "gif"];
pub const VIDEO_EXTS: &[&str] = &["mp4", "avi", "mov", "mkv", "wmv", "flv", "webm", "m4v", "mpg", "mpeg"];
pub const SHADER_EXTS: &[&str] = &["glsl", "frag"];
pub const AUDIO_EXTS: &[&str] = &["mp3", "ogg", "wav", "flac"];

impl AssetKind {
    pub fn from_ext(ext: &str) -> Option<Self> {
        let ext = ext.to_ascii_lowercase();
        let has = |list: &[&str]| list.contains(&ext.as_str());
        if has(IMAGE_EXTS) {
            Some(Self::Image)
        } else if has(VIDEO_EXTS) {
            Some(Self::Video)
        } else if has(SHADER_EXTS) {
            Some(Self::Shader)
        } else if has(AUDIO_EXTS) {
            Some(Self::Audio)
        } else {
            None
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct AssetEntry {
    /// File name, e.g. `lisa.jpg`.
    pub name: String,
    #[serde(rename = "type")]
    pub kind: AssetKind,
    /// Path relative to the asset root, `/`-separated.
    pub path: String,
}

pub trait AssetStore: Send + Sync {
    fn list(&self) -> Vec<AssetEntry>;
    fn read(&self, entry: &AssetEntry) -> Result<Vec<u8>, String>;
    /// A file next to the asset with another extension (shader cards: `x.glsl` -> `x.json`).
    fn read_sidecar(&self, entry: &AssetEntry, ext: &str) -> Result<Vec<u8>, String>;
    /// A file by path relative to the asset root (shader includes and iChannel textures).
    fn read_path(&self, path: &str) -> Result<Vec<u8>, String>;
    /// Filesystem path for tools that need one (ffmpeg, audio); `None` on the web.
    fn local_path(&self, entry: &AssetEntry) -> Option<String>;
    /// Adds an opened file (replacing one with the same name) and returns its entry, or `None`
    /// for a shader card (`.json`), which is stored for its shader but not listed. Only a
    /// [`LayeredStore`] accepts files; the other stores are read-only.
    fn add_file(&self, name: &str, source: FileSource) -> Result<Option<AssetEntry>, String> {
        let _ = (name, source);
        Err("this asset store is read-only".into())
    }
}

/// MIME type for a file name (blob URLs in the browser; media elements also sniff the bytes).
pub fn mime_for(name: &str) -> &'static str {
    let ext = name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default();
    match ext.as_str() {
        "jpg" | "jpeg" => "image/jpeg",
        "png" => "image/png",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "bmp" => "image/bmp",
        "tiff" => "image/tiff",
        "mp4" | "m4v" => "video/mp4",
        "webm" => "video/webm",
        "mov" => "video/quicktime",
        "mkv" => "video/x-matroska",
        "avi" => "video/x-msvideo",
        "mpg" | "mpeg" => "video/mpeg",
        "mp3" => "audio/mpeg",
        "ogg" => "audio/ogg",
        "wav" => "audio/wav",
        "flac" => "audio/flac",
        "json" => "application/json",
        "glsl" | "frag" => "text/plain",
        _ => "application/octet-stream",
    }
}

/// Stable sort by lower-case file name (the Python browser's order), then path.
fn sort_entries(entries: &mut [AssetEntry]) {
    entries.sort_by(|a, b| (a.name.to_lowercase(), &a.path).cmp(&(b.name.to_lowercase(), &b.path)));
}

/// The path next to `path` with another extension (`x.glsl` -> `x.json`).
pub fn sidecar_path(path: &str, ext: &str) -> String {
    match path.rsplit_once('.') {
        Some((stem, _)) => format!("{stem}.{ext}"),
        None => format!("{path}.{ext}"),
    }
}

/// Assets under a folder (native). Scans the root and its subfolders, sorted by lower-case name.
#[cfg(not(target_arch = "wasm32"))]
pub struct FsStore {
    pub root: std::path::PathBuf,
}

#[cfg(not(target_arch = "wasm32"))]
impl FsStore {
    fn scan(dir: &std::path::Path, root: &std::path::Path, out: &mut Vec<AssetEntry>, depth: usize) {
        let Ok(read) = std::fs::read_dir(dir) else { return };
        for item in read.flatten() {
            let path = item.path();
            if path.is_dir() {
                if depth < 3 {
                    Self::scan(&path, root, out, depth + 1);
                }
                continue;
            }
            let Some(kind) = path.extension().and_then(|e| e.to_str()).and_then(AssetKind::from_ext) else { continue };
            let rel = path.strip_prefix(root).unwrap_or(&path).to_string_lossy().replace('\\', "/");
            let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            out.push(AssetEntry { name, kind, path: rel });
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl AssetStore for FsStore {
    fn list(&self) -> Vec<AssetEntry> {
        let mut out = Vec::new();
        Self::scan(&self.root, &self.root, &mut out, 0);
        sort_entries(&mut out);
        out
    }
    fn read(&self, entry: &AssetEntry) -> Result<Vec<u8>, String> {
        self.read_path(&entry.path)
    }
    fn read_sidecar(&self, entry: &AssetEntry, ext: &str) -> Result<Vec<u8>, String> {
        self.read_path(&sidecar_path(&entry.path, ext))
    }
    fn read_path(&self, path: &str) -> Result<Vec<u8>, String> {
        let full = self.root.join(path);
        std::fs::read(&full).map_err(|e| format!("{}: {e}", full.display()))
    }
    fn local_path(&self, entry: &AssetEntry) -> Option<String> {
        Some(self.root.join(&entry.path).to_string_lossy().into_owned())
    }
}

/// Assets compiled into the binary (the web build has no filesystem).
pub struct EmbeddedStore {
    pub files: &'static [(&'static str, &'static [u8])],
}

impl AssetStore for EmbeddedStore {
    fn list(&self) -> Vec<AssetEntry> {
        let mut out: Vec<AssetEntry> = self
            .files
            .iter()
            .filter_map(|(path, _)| {
                let ext = path.rsplit('.').next()?;
                let kind = AssetKind::from_ext(ext)?;
                let name = path.rsplit('/').next().unwrap_or(path).to_owned();
                Some(AssetEntry { name, kind, path: (*path).to_owned() })
            })
            .collect();
        sort_entries(&mut out);
        out
    }
    fn read(&self, entry: &AssetEntry) -> Result<Vec<u8>, String> {
        self.read_path(&entry.path)
    }
    fn read_sidecar(&self, entry: &AssetEntry, ext: &str) -> Result<Vec<u8>, String> {
        self.read_path(&sidecar_path(&entry.path, ext))
    }
    fn read_path(&self, path: &str) -> Result<Vec<u8>, String> {
        self.files
            .iter()
            .find(|(p, _)| *p == path)
            .map(|(_, b)| b.to_vec())
            .ok_or_else(|| format!("{path}: not bundled"))
    }
    fn local_path(&self, _entry: &AssetEntry) -> Option<String> {
        None
    }
}

/// Where an opened file's bytes are.
#[derive(Clone)]
pub enum FileSource {
    /// Bytes in memory: dropped or picked in the browser, or sent base64-encoded to `add_asset`.
    Bytes(Arc<[u8]>),
    /// A file on disk, read when needed (dropped or opened in the desktop app).
    #[cfg(not(target_arch = "wasm32"))]
    Path(std::path::PathBuf),
}

impl std::fmt::Debug for FileSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            FileSource::Bytes(b) => write!(f, "Bytes({} bytes)", b.len()),
            #[cfg(not(target_arch = "wasm32"))]
            FileSource::Path(p) => write!(f, "Path({})", p.display()),
        }
    }
}

/// Folder that opened files appear under in the asset list (`opened/<name>`).
pub const OPENED_DIR: &str = "opened";

/// File name of an opened file: the last path component, without control characters. `None` if
/// nothing is left or the name only has a leading dot.
pub fn opened_name(name: &str) -> Option<String> {
    let base = name.rsplit(['/', '\\']).next().unwrap_or(name);
    let clean: String = base.chars().filter(|c| !c.is_control()).collect();
    let clean = clean.trim();
    (!clean.is_empty() && clean != "." && clean != "..").then(|| clean.to_owned())
}

struct Opened {
    name: String,
    /// `opened/<name>`.
    path: String,
    /// `None` for a shader card (`.json`): readable as a sidecar, but not listed.
    kind: Option<AssetKind>,
    source: FileSource,
    /// Copy of in-memory bytes on disk, written the first time a tool needs a path.
    #[cfg(not(target_arch = "wasm32"))]
    temp: std::sync::OnceLock<Option<std::path::PathBuf>>,
}

impl Opened {
    fn read(&self) -> Result<Vec<u8>, String> {
        match &self.source {
            FileSource::Bytes(b) => Ok(b.to_vec()),
            #[cfg(not(target_arch = "wasm32"))]
            FileSource::Path(p) => std::fs::read(p).map_err(|e| format!("{}: {e}", p.display())),
        }
    }
}

/// A base store plus the files the user opened. Opened files are listed under `opened/` (an
/// opened file replaces an earlier one with the same name) and every read (`read_path`, which
/// shader includes and iChannel textures use, too) sees them before the base store. The same
/// `Arc` is given to the kernel and to the display host.
///
/// In the desktop app ffmpeg and the audio decoder need a file path: a file opened from disk
/// keeps its own, and in-memory bytes are copied to the system temp folder on first use (removed
/// when the store is dropped).
pub struct LayeredStore {
    base: Arc<dyn AssetStore>,
    opened: RwLock<Vec<Opened>>,
    #[cfg(not(target_arch = "wasm32"))]
    temp_dir: std::path::PathBuf,
    #[cfg(not(target_arch = "wasm32"))]
    temp_count: std::sync::atomic::AtomicU64,
}

impl LayeredStore {
    pub fn new(base: Arc<dyn AssetStore>) -> Self {
        Self {
            base,
            opened: RwLock::new(Vec::new()),
            #[cfg(not(target_arch = "wasm32"))]
            temp_dir: std::env::temp_dir().join(format!("dithergl-{}", std::process::id())),
            #[cfg(not(target_arch = "wasm32"))]
            temp_count: std::sync::atomic::AtomicU64::new(0),
        }
    }

    fn with_opened<R>(&self, path: &str, f: impl FnOnce(&Opened) -> R) -> Option<R> {
        let opened = self.opened.read().unwrap_or_else(|e| e.into_inner());
        opened.iter().find(|o| o.path == path).map(f)
    }

    /// Number of opened files (listed or not).
    pub fn opened_count(&self) -> usize {
        self.opened.read().map(|o| o.len()).unwrap_or(0)
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn temp_copy(&self, o: &Opened) -> Option<String> {
        let FileSource::Bytes(bytes) = &o.source else { return None };
        let path = o.temp.get_or_init(|| {
            // One folder per copy, so the file keeps its name and a replaced file never clashes.
            let n = self.temp_count.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let dir = self.temp_dir.join(n.to_string());
            let file = dir.join(&o.name);
            match std::fs::create_dir_all(&dir).and_then(|_| std::fs::write(&file, bytes)) {
                Ok(()) => Some(file),
                Err(e) => {
                    log::error!("cannot write {}: {e}", file.display());
                    None
                }
            }
        });
        path.as_ref().map(|p| p.to_string_lossy().into_owned())
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl Drop for LayeredStore {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.temp_dir);
    }
}

impl AssetStore for LayeredStore {
    fn list(&self) -> Vec<AssetEntry> {
        let mut out = self.base.list();
        let opened = self.opened.read().unwrap_or_else(|e| e.into_inner());
        out.extend(
            opened
                .iter()
                .filter_map(|o| Some(AssetEntry { name: o.name.clone(), kind: o.kind?, path: o.path.clone() })),
        );
        sort_entries(&mut out);
        out
    }
    fn read(&self, entry: &AssetEntry) -> Result<Vec<u8>, String> {
        self.read_path(&entry.path)
    }
    fn read_sidecar(&self, entry: &AssetEntry, ext: &str) -> Result<Vec<u8>, String> {
        let sidecar = sidecar_path(&entry.path, ext);
        if let Some(bytes) = self.with_opened(&sidecar, Opened::read) {
            return bytes;
        }
        // A file opened from disk finds the card next to it (`x.glsl` -> `x.json`).
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(Some(p)) = self.with_opened(&entry.path, |o| match &o.source {
            FileSource::Path(p) => Some(p.with_extension(ext)),
            FileSource::Bytes(_) => None,
        }) {
            return std::fs::read(&p).map_err(|e| format!("{}: {e}", p.display()));
        }
        self.base.read_sidecar(entry, ext)
    }
    fn read_path(&self, path: &str) -> Result<Vec<u8>, String> {
        match self.with_opened(path, Opened::read) {
            Some(bytes) => bytes,
            None => self.base.read_path(path),
        }
    }
    fn local_path(&self, entry: &AssetEntry) -> Option<String> {
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(local) = self.with_opened(&entry.path, |o| match &o.source {
            FileSource::Path(p) => Some(p.to_string_lossy().into_owned()),
            FileSource::Bytes(_) => self.temp_copy(o),
        }) {
            return local;
        }
        #[cfg(target_arch = "wasm32")]
        if self.with_opened(&entry.path, |_| ()).is_some() {
            return None;
        }
        self.base.local_path(entry)
    }
    fn add_file(&self, name: &str, source: FileSource) -> Result<Option<AssetEntry>, String> {
        let name = opened_name(name).ok_or_else(|| format!("'{name}' is not a usable file name"))?;
        let ext = name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default();
        let kind = AssetKind::from_ext(&ext);
        if kind.is_none() && ext != "json" {
            return Err(format!(
                "{name}: unsupported file type (images: {}; videos: {}; shaders: {}; audio: {})",
                IMAGE_EXTS.join(" "),
                VIDEO_EXTS.join(" "),
                SHADER_EXTS.join(" "),
                AUDIO_EXTS.join(" ")
            ));
        }
        #[cfg(not(target_arch = "wasm32"))]
        if let FileSource::Path(p) = &source {
            if !p.is_file() {
                return Err(format!("{}: not a file", p.display()));
            }
        }
        let path = format!("{OPENED_DIR}/{name}");
        let item = Opened {
            name: name.clone(),
            path: path.clone(),
            kind,
            source,
            #[cfg(not(target_arch = "wasm32"))]
            temp: std::sync::OnceLock::new(),
        };
        let mut opened = self.opened.write().unwrap_or_else(|e| e.into_inner());
        match opened.iter_mut().find(|o| o.path == path) {
            Some(old) => {
                #[cfg(not(target_arch = "wasm32"))]
                if let Some(Some(p)) = old.temp.get() {
                    let _ = std::fs::remove_file(p);
                }
                *old = item;
            }
            None => opened.push(item),
        }
        Ok(kind.map(|kind| AssetEntry { name, kind, path }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_store_lists_by_kind_and_reads_sidecars() {
        static FILES: &[(&str, &[u8])] =
            &[("shaders/a.glsl", b"void main(){}"), ("shaders/a.json", b"{}"), ("b.jpg", b"x"), ("notes.txt", b"")];
        let store = EmbeddedStore { files: FILES };
        let list = store.list();
        assert_eq!(list.iter().map(|e| e.name.as_str()).collect::<Vec<_>>(), ["a.glsl", "b.jpg"]);
        assert_eq!(store.read_sidecar(&list[0], "json").unwrap(), b"{}");
        assert!(store.read_path("nope").is_err());
    }

    fn layered() -> LayeredStore {
        static FILES: &[(&str, &[u8])] = &[("b.jpg", b"base"), ("shaders/a.glsl", b"void main(){}")];
        LayeredStore::new(Arc::new(EmbeddedStore { files: FILES }))
    }

    fn bytes(b: &[u8]) -> FileSource {
        FileSource::Bytes(Arc::from(b))
    }

    #[test]
    fn layered_store_lists_and_reads_opened_files_over_the_base() {
        let store = layered();
        let entry = store.add_file("C:\\pics\\Drop.PNG", bytes(b"png")).unwrap().unwrap();
        assert_eq!(
            (entry.name.as_str(), entry.path.as_str(), entry.kind),
            ("Drop.PNG", "opened/Drop.PNG", AssetKind::Image)
        );
        let names: Vec<String> = store.list().iter().map(|e| e.path.clone()).collect();
        assert_eq!(names, ["shaders/a.glsl", "b.jpg", "opened/Drop.PNG"]);
        assert_eq!(store.read(&entry).unwrap(), b"png");
        // read_path (shader iChannel inputs and includes) sees opened files and the base.
        assert_eq!(store.read_path("opened/Drop.PNG").unwrap(), b"png");
        assert_eq!(store.read_path("b.jpg").unwrap(), b"base");
        // Re-adding a name replaces it.
        store.add_file("Drop.PNG", bytes(b"v2")).unwrap();
        assert_eq!(store.read_path("opened/Drop.PNG").unwrap(), b"v2");
        assert_eq!(store.list().len(), 3);
    }

    #[test]
    fn layered_store_rejects_unknown_types_and_keeps_cards_unlisted() {
        let store = layered();
        assert!(store.add_file("notes.txt", bytes(b"")).unwrap_err().contains("unsupported file type"));
        assert!(store.add_file("../", bytes(b"")).is_err());
        let shader = store.add_file("wave.glsl", bytes(b"void main(){}")).unwrap().unwrap();
        assert!(store.add_file("wave.json", bytes(b"{\"title\": \"Wave\"}")).unwrap().is_none());
        assert_eq!(store.list().iter().filter(|e| e.path.starts_with("opened/")).count(), 1);
        assert_eq!(store.read_sidecar(&shader, "json").unwrap(), b"{\"title\": \"Wave\"}");
        assert_eq!(store.opened_count(), 2);
        // The read-only stores refuse.
        assert!(EmbeddedStore { files: &[] }.add_file("a.png", bytes(b"")).is_err());
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn layered_store_gives_tools_a_file_path() {
        let dir = std::env::temp_dir().join(format!("dithergl-store-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let on_disk = dir.join("clip.mp4");
        std::fs::write(&on_disk, b"mp4").unwrap();
        std::fs::write(dir.join("clip.json"), b"{}").unwrap();
        let store = layered();
        // Opened from disk: its own path, and its sidecar next to it.
        let entry = store.add_file("clip.mp4", FileSource::Path(on_disk.clone())).unwrap().unwrap();
        assert_eq!(entry.kind, AssetKind::Video);
        assert_eq!(store.local_path(&entry).as_deref(), Some(on_disk.to_string_lossy().as_ref()));
        assert_eq!(store.read(&entry).unwrap(), b"mp4");
        assert_eq!(store.read_sidecar(&entry, "json").unwrap(), b"{}");
        assert!(store.add_file("gone.mp4", FileSource::Path(dir.join("gone.mp4"))).is_err());
        // In memory: copied to a temp file once, removed with the store.
        let song = store.add_file("song.ogg", bytes(b"ogg")).unwrap().unwrap();
        let temp = store.local_path(&song).unwrap();
        assert_eq!(std::fs::read(&temp).unwrap(), b"ogg");
        assert_eq!(store.local_path(&song).unwrap(), temp);
        assert!(temp.ends_with("song.ogg"));
        drop(store);
        assert!(!std::path::Path::new(&temp).exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
