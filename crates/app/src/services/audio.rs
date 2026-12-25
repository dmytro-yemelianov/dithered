//! `audio` service: plays one music track at a time (Python `asset_audio`, which had no UI and
//! was reachable only through API `load_asset`).
//!
//! Native playback uses `rodio` (pure Rust decoding of ogg, wav, mp3 and flac). The output device
//! is opened on the first play, so a machine without audio (CI, a headless server) never touches
//! one until asked; if none can be opened the service logs it and keeps running, and the playback
//! commands fail with a `FAILED` error. Tracker formats (mod/xm/s3m/it) are not supported.
//!
//! On the web the track plays in an `HTMLAudioElement` from a blob URL of the asset's bytes (which
//! arrive attached to `audio.play`), with the same commands; `file` in `audio_status` is then that
//! blob URL. The browser decodes the formats it knows (mp3, ogg, wav and flac in current
//! browsers). A `play()` the browser refuses (autoplay policy before any user gesture) is
//! reported in `error`.
//!
//! Events in: `audio.play` {name, path, file} (+ `AssetBytes` on the web). Events out:
//! `audio.ended` {name} when a track finishes without looping, `notice` {level, text} when a track
//! cannot play.

use dither_kernel::{json, CommandSpec, Context, Error, Event, Service, Value};

use crate::services::assets::AssetService;
use crate::store::AssetKind;

#[derive(Debug, Clone)]
struct Track {
    name: String,
    file: String,
}

pub struct AudioService {
    volume: f32,
    looping: bool,
    track: Option<Track>,
    /// The track was playing at the last check (for `audio.ended`).
    was_playing: bool,
    out: Output,
}

impl Default for AudioService {
    fn default() -> Self {
        Self::new()
    }
}

impl AudioService {
    /// Opens the default output device on the first play.
    pub fn new() -> Self {
        Self { volume: 1.0, looping: false, track: None, was_playing: false, out: Output::Unopened }
    }

    /// Never opens a device (tests, headless runs): playback commands fail, settings still work.
    pub fn without_output() -> Self {
        Self { out: Output::Disabled("audio output is disabled".into()), ..Self::new() }
    }

    pub fn is_playing(&self) -> bool {
        self.out.device_ref().is_some_and(|d| d.playing())
    }

    /// The `audio_status` reply.
    pub fn status(&self) -> Value {
        let device = self.out.device_ref();
        let error = self.out.error().map(str::to_owned).or_else(|| device.and_then(|d| d.error()));
        json!({
            "output": self.out.state(),
            "error": error,
            "name": self.track.as_ref().map(|t| t.name.clone()),
            "file": self.track.as_ref().map(|t| t.file.clone()),
            "playing": device.is_some_and(|d| d.playing()),
            "paused": device.is_some_and(|d| d.paused()),
            "loop": self.looping,
            "volume": self.volume,
            "position": device.map_or(0.0, |d| d.position()),
            "duration": device.and_then(|d| d.duration()),
        })
    }

    fn play_file(&mut self, name: &str, file: &str) -> Result<(), String> {
        let device = self.out.ensure()?;
        device.play(file, self.volume, self.looping)?;
        log::info!("playing audio: {file}");
        self.track = Some(Track { name: name.to_owned(), file: file.to_owned() });
        self.was_playing = true;
        Ok(())
    }

    /// `play` with a name: a file path, or an audio asset (loaded through `load_asset`, whose
    /// `audio.play` event starts it before the outer call returns).
    fn play_named(&mut self, cx: &mut Context<'_>, name: &str) -> Result<(), Error> {
        let path = std::path::Path::new(name);
        if path.is_file() {
            let short = path.file_name().map_or(name.to_owned(), |n| n.to_string_lossy().into_owned());
            return self.play_file(&short, name).map_err(Error::failed);
        }
        let kind = cx
            .query::<AssetService>()
            .and_then(|a| a.entries().iter().find(|e| e.name == name || e.path == name).map(|e| e.kind));
        match kind {
            None => Err(Error::invalid(format!("No audio asset named '{name}'"))),
            Some(AssetKind::Audio) => {
                self.out.ensure().map_err(Error::failed)?;
                cx.call("load_asset", json!({"name": name})).map(|_| ())
            }
            Some(_) => Err(Error::invalid(format!("'{name}' is not an audio asset"))),
        }
    }

    /// `play` without a name: resume a paused track, or play the last track again.
    fn play_current(&mut self) -> Result<(), String> {
        if let Some(d) = self.out.device().filter(|d| d.paused() && !d.finished()) {
            d.resume();
            self.was_playing = true;
            return Ok(());
        }
        let track = self.track.clone().ok_or("no audio loaded")?;
        self.play_file(&track.name, &track.file)
    }

    fn control(&mut self, cx: &mut Context<'_>, p: &Value) -> Result<(), Error> {
        let action = p["action"].as_str().unwrap_or_default();
        let failed = |e: &str| Error::failed(e.to_owned());
        match action {
            "play" => match p["name"].as_str() {
                Some(name) => self.play_named(cx, name),
                None => self.play_current().map_err(|e| failed(&e)),
            },
            "stop" => {
                if let Some(d) = self.out.device() {
                    d.stop();
                }
                self.was_playing = false;
                Ok(())
            }
            "pause" => {
                let d = self.out.device().filter(|d| !d.finished()).ok_or_else(|| failed("no audio is playing"))?;
                d.pause();
                self.was_playing = false;
                Ok(())
            }
            "resume" => {
                let d = self.out.device().filter(|d| !d.finished()).ok_or_else(|| failed("no audio is paused"))?;
                d.resume();
                self.was_playing = true;
                Ok(())
            }
            "toggle" if self.is_playing() => {
                if let Some(d) = self.out.device() {
                    d.pause();
                }
                self.was_playing = false;
                Ok(())
            }
            "toggle" => self.play_current().map_err(|e| failed(&e)),
            "toggle_loop" => {
                self.looping = !self.looping;
                if let Some(d) = self.out.device() {
                    d.set_looping(self.looping);
                }
                Ok(())
            }
            other => Err(Error::invalid(format!("unknown action '{other}'"))),
        }
    }
}

impl Service for AudioService {
    fn name(&self) -> &'static str {
        "audio"
    }

    fn commands(&self) -> Vec<CommandSpec> {
        vec![
            CommandSpec::new(
                "audio_control",
                "Play (an audio asset or file given as 'name', else resume or replay the last track), stop, pause, \
                 resume, toggle play/pause, or toggle_loop.",
            )
            .arg(
                "action",
                json!({"type": "string", "enum": ["play", "stop", "pause", "resume", "toggle", "toggle_loop"]}),
            )
            .param("name", json!({"type": "string"})),
            CommandSpec::new("set_volume", "Music volume, 0 (silent) to 1.")
                .arg("volume", json!({"type": "number", "minimum": 0, "maximum": 1})),
            CommandSpec::new(
                "audio_status",
                "Audio output state, current track, playing/paused, loop, volume, position and duration (seconds).",
            )
            .read_only(),
        ]
    }

    fn handle(&mut self, cx: &mut Context<'_>, method: &str, p: Value) -> Result<Value, Error> {
        match method {
            "audio_control" => {
                self.control(cx, &p)?;
                Ok(self.status())
            }
            "set_volume" => {
                self.volume = p["volume"].as_f64().unwrap_or(1.0).clamp(0.0, 1.0) as f32;
                if let Some(d) = self.out.device() {
                    d.set_volume(self.volume);
                }
                Ok(self.status())
            }
            "audio_status" => Ok(self.status()),
            _ => Err(Error::not_found(method.to_owned())),
        }
    }

    fn subscriptions(&self) -> Vec<&'static str> {
        vec!["audio.play"]
    }

    fn on_event(&mut self, cx: &mut Context<'_>, event: &Event) {
        if event.topic != "audio.play" {
            return;
        }
        let name = event.data["name"].as_str().unwrap_or("audio").to_owned();
        // The web build plays the attached bytes from a blob URL.
        #[cfg(target_arch = "wasm32")]
        let blob_url = event.get::<crate::services::assets::AssetBytes>().map(|b| {
            crate::web::media::object_url(&b.bytes, b.mime).and_then(|url| {
                let played = self.play_file(&name, &url);
                if played.is_err() {
                    crate::web::media::revoke(&url);
                }
                played
            })
        });
        #[cfg(not(target_arch = "wasm32"))]
        let blob_url: Option<Result<(), String>> = None;
        let result = match (blob_url, event.data["file"].as_str()) {
            (Some(played), _) => played,
            (None, Some(file)) => self.play_file(&name, file),
            (None, None) => Err("audio needs a local file".into()),
        };
        if let Err(e) = result {
            log::warn!("cannot play {name}: {e}");
            cx.publish("notice", json!({"level": "warning", "text": format!("Cannot play {name}: {e}")}));
        }
    }

    fn tick(&mut self, cx: &mut Context<'_>) {
        if self.was_playing && self.out.device_ref().is_none_or(|d| d.finished()) {
            self.was_playing = false;
            if let Some(t) = &self.track {
                cx.publish("audio.ended", json!({"name": t.name}));
            }
        }
    }
}

/// The output device, opened lazily.
enum Output {
    Unopened,
    /// Opening failed; retried on the next play.
    Failed(String),
    /// Never opened (see [`AudioService::without_output`]).
    Disabled(String),
    /// Boxed: the device is much larger than the other variants.
    Open(Box<Device>),
}

impl Output {
    fn ensure(&mut self) -> Result<&mut Device, String> {
        if matches!(self, Output::Unopened | Output::Failed(_)) {
            *self = match Output::open_device() {
                Ok(d) => Output::Open(Box::new(d)),
                Err(e) => {
                    log::warn!("audio output unavailable: {e}");
                    Output::Failed(e)
                }
            };
        }
        match self {
            Output::Open(d) => Ok(d),
            Output::Failed(e) | Output::Disabled(e) => Err(format!("no audio output: {e}")),
            Output::Unopened => Err("no audio output".into()),
        }
    }

    fn device(&mut self) -> Option<&mut Device> {
        match self {
            Output::Open(d) => Some(d),
            _ => None,
        }
    }

    fn device_ref(&self) -> Option<&Device> {
        match self {
            Output::Open(d) => Some(d),
            _ => None,
        }
    }

    fn state(&self) -> &'static str {
        match self {
            Output::Unopened => "not_opened",
            Output::Open(_) => "open",
            Output::Failed(_) | Output::Disabled(_) => "unavailable",
        }
    }

    fn error(&self) -> Option<&str> {
        match self {
            Output::Failed(e) | Output::Disabled(e) => Some(e),
            _ => None,
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
use native::Device;

#[cfg(not(target_arch = "wasm32"))]
mod native {
    use std::fs::File;
    use std::io::BufReader;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;
    use std::time::Duration;

    use rodio::source::SeekError;
    use rodio::{ChannelCount, Decoder, DeviceSinkBuilder, MixerDeviceSink, Player, Sample, SampleRate, Source};

    type FileDecoder = Decoder<BufReader<File>>;

    fn open_decoder(path: &str) -> Result<FileDecoder, String> {
        let file = File::open(path).map_err(|e| format!("{path}: {e}"))?;
        Decoder::try_from(file).map_err(|e| format!("cannot decode {path}: {e}"))
    }

    /// A file that starts over at its end while `looping` is set, which can change while it plays.
    struct Looping {
        inner: FileDecoder,
        path: String,
        looping: Arc<AtomicBool>,
    }

    impl Iterator for Looping {
        type Item = Sample;

        fn next(&mut self) -> Option<Sample> {
            if let Some(s) = self.inner.next() {
                return Some(s);
            }
            if !self.looping.load(Ordering::Relaxed) {
                return None;
            }
            self.inner = open_decoder(&self.path).ok()?;
            self.inner.next()
        }
    }

    impl Source for Looping {
        fn current_span_len(&self) -> Option<usize> {
            match self.inner.current_span_len() {
                Some(0) if self.looping.load(Ordering::Relaxed) => None,
                other => other,
            }
        }
        fn channels(&self) -> ChannelCount {
            self.inner.channels()
        }
        fn sample_rate(&self) -> SampleRate {
            self.inner.sample_rate()
        }
        fn total_duration(&self) -> Option<Duration> {
            None
        }
        fn try_seek(&mut self, pos: Duration) -> Result<(), SeekError> {
            self.inner.try_seek(pos)
        }
    }

    /// An open output device and the track playing on it.
    pub struct Device {
        sink: MixerDeviceSink,
        player: Option<Player>,
        looping: Arc<AtomicBool>,
        duration: Option<Duration>,
    }

    impl Device {
        pub fn open() -> Result<Self, String> {
            // cpal can panic on unusual audio setups; no device must never take the app down.
            let opened = std::panic::catch_unwind(DeviceSinkBuilder::open_default_sink)
                .map_err(|_| "the audio backend panicked while opening the device".to_owned())?;
            let mut sink = opened.map_err(|e| e.to_string())?;
            sink.log_on_drop(false);
            log::info!("audio output opened: {:?}", sink.config());
            Ok(Self { sink, player: None, looping: Arc::new(AtomicBool::new(false)), duration: None })
        }

        pub fn play(&mut self, file: &str, volume: f32, looping: bool) -> Result<(), String> {
            let decoder = open_decoder(file)?;
            self.stop();
            self.duration = decoder.total_duration();
            self.looping.store(looping, Ordering::Relaxed);
            let player = Player::connect_new(self.sink.mixer());
            player.set_volume(volume);
            player.append(Looping { inner: decoder, path: file.to_owned(), looping: self.looping.clone() });
            self.player = Some(player);
            Ok(())
        }

        pub fn stop(&mut self) {
            if let Some(p) = self.player.take() {
                p.stop();
            }
        }

        pub fn pause(&self) {
            if let Some(p) = &self.player {
                p.pause();
            }
        }

        pub fn resume(&self) {
            if let Some(p) = &self.player {
                p.play();
            }
        }

        pub fn set_volume(&self, volume: f32) {
            if let Some(p) = &self.player {
                p.set_volume(volume);
            }
        }

        pub fn set_looping(&self, looping: bool) {
            self.looping.store(looping, Ordering::Relaxed);
        }

        pub fn finished(&self) -> bool {
            self.player.as_ref().is_none_or(|p| p.empty())
        }

        pub fn paused(&self) -> bool {
            !self.finished() && self.player.as_ref().is_some_and(|p| p.is_paused())
        }

        pub fn playing(&self) -> bool {
            !self.finished() && !self.paused()
        }

        /// Seconds into the track (wrapped when looping).
        pub fn position(&self) -> f64 {
            let pos = self.player.as_ref().map_or(0.0, |p| p.get_pos().as_secs_f64());
            match self.duration.map(|d| d.as_secs_f64()) {
                Some(d) if d > 0.0 && self.looping.load(Ordering::Relaxed) => pos % d,
                _ => pos,
            }
        }

        pub fn duration(&self) -> Option<f64> {
            self.duration.map(|d| d.as_secs_f64())
        }

        /// Playback errors surface when a track is opened (`play`), so there is none to report.
        pub fn error(&self) -> Option<String> {
            None
        }
    }
}

/// The web output: an `<audio>` element (`file` is a blob URL it takes ownership of).
#[cfg(target_arch = "wasm32")]
type Device = crate::web::media::AudioPlayer;

#[cfg(target_arch = "wasm32")]
impl Output {
    fn open_device() -> Result<Device, String> {
        Device::new()
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl Output {
    fn open_device() -> Result<Device, String> {
        Device::open()
    }
}
