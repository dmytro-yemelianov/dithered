//! `video` service: plays a video file and publishes the frame that is due as `source.frame`
//! (Python `VideoLoader` + `asset_video` + the video controls panel).
//!
//! Decoding runs in an external `ffmpeg` process that writes raw RGB24 frames to a pipe. A reader
//! thread hands them over through a small bounded channel, so a long video is never buffered in
//! memory. Playback follows a media clock (kernel time x speed): frames are dropped when the host
//! renders slower than the video and held when it renders faster (Python advanced at most one
//! frame per render frame, so it drifted slow).
//!
//! On the web there is no ffmpeg: the file (attached to `source.video` as `AssetBytes`) plays in
//! a muted `HTMLVideoElement` from a blob URL, which also does looping, seeking and speed. Each
//! time the element presents a new frame (`requestVideoFrameCallback`, else when `currentTime`
//! moves) it is drawn on an offscreen 2D canvas, read back and published as the same
//! `source.frame` event, so the host and renderer are unchanged. The frame rate, which the element
//! does not report, is measured from presented frames.
//!
//! Events in: `source.video` {name, path, file} opens and plays a video (with an `AssetBytes`
//! attachment on the web); `source.loaded` and `source.shader` close it and release the decoder
//! (in Python nothing could dismiss a video).
//! Events out: `source.frame` {name, width, height, aspect, frame, time} with an
//! `Arc<SourceImage>`, `video.opened` (the `video_status` shape), `video.ended` {name},
//! `video.closed` {name}, and `notice` {level, text} on failures.

// The ffmpeg decoder is native-only; on wasm loading a video reports that it is unavailable.
#![cfg_attr(target_arch = "wasm32", allow(dead_code))]

use std::sync::Arc;

use dither_kernel::{json, Attachment, CommandSpec, Context, Error, Event, Service, Value};
use serde::Serialize;

use crate::services::assets::SourceImage;
#[cfg(target_arch = "wasm32")]
use web::WebVideo;

/// Used when the file reports no usable frame rate (Python divided by zero on fps == 0).
pub const DEFAULT_FPS: f64 = 30.0;
pub const MIN_SPEED: f64 = 0.1;
pub const MAX_SPEED: f64 = 4.0;

/// What `ffprobe` reports about the first video stream.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct VideoInfo {
    /// Size of the decoded frames (after ffmpeg's auto-rotation).
    pub width: u32,
    pub height: u32,
    pub fps: f64,
    pub duration: Option<f64>,
    pub frames: Option<u64>,
    /// Display aspect, width / height with the sample aspect ratio applied.
    pub aspect: f32,
}

/// Parses `"30000/1001"`, `"16:9"` or `"25"`. Zero, negative and non-finite values are `None`.
fn parse_ratio(s: &str) -> Option<f64> {
    let s = s.trim();
    let value = match s.split_once(['/', ':']) {
        Some((n, d)) => n.trim().parse::<f64>().ok()? / d.trim().parse::<f64>().ok()?,
        None => s.parse::<f64>().ok()?,
    };
    (value.is_finite() && value > 0.0).then_some(value)
}

fn json_f64(v: &Value) -> Option<f64> {
    v.as_f64().or_else(|| v.as_str().and_then(|s| s.trim().parse().ok())).filter(|x: &f64| x.is_finite())
}

/// Reads `ffprobe -show_streams -show_format -of json` output for the first video stream.
pub fn parse_probe(v: &Value) -> Result<VideoInfo, String> {
    let stream = v["streams"].as_array().and_then(|s| s.first()).ok_or("the file has no video stream")?;
    let coded_w = stream["width"].as_u64().unwrap_or(0) as u32;
    let coded_h = stream["height"].as_u64().unwrap_or(0) as u32;
    if coded_w == 0 || coded_h == 0 {
        return Err("the video stream has no frame size".into());
    }
    let fps = ["avg_frame_rate", "r_frame_rate"]
        .iter()
        .filter_map(|k| stream[*k].as_str().and_then(parse_ratio))
        .find(|f| *f < 1000.0)
        .unwrap_or(DEFAULT_FPS);
    let duration = json_f64(&stream["duration"]).or_else(|| json_f64(&v["format"]["duration"])).filter(|d| *d > 0.0);
    let frames = json_f64(&stream["nb_frames"])
        .map(|n| n as u64)
        .filter(|n| *n > 0)
        .or_else(|| duration.map(|d| (d * fps).round() as u64).filter(|n| *n > 0));
    let sar = stream["sample_aspect_ratio"].as_str().and_then(parse_ratio).unwrap_or(1.0);
    // ffmpeg rotates frames by the display matrix, so a 90-degree rotation swaps the axes.
    let rotation = stream["side_data_list"]
        .as_array()
        .and_then(|list| list.iter().find_map(|d| json_f64(&d["rotation"])))
        .or_else(|| json_f64(&stream["tags"]["rotate"]))
        .unwrap_or(0.0);
    let quarter_turn = (rotation.round() as i64).rem_euclid(180) == 90;
    let display = coded_w as f64 * sar / coded_h as f64;
    let (width, height, aspect) =
        if quarter_turn { (coded_h, coded_w, 1.0 / display) } else { (coded_w, coded_h, display) };
    Ok(VideoInfo { width, height, fps, duration, frames, aspect: aspect as f32 })
}

/// Index of the frame shown at media time `t`.
pub fn frame_at(t: f64, fps: f64) -> u64 {
    (t.max(0.0) * fps + 1e-6).floor() as u64
}

/// Media time: runs at `speed` while playing, frozen while paused.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Clock {
    media: f64,
    wall: f64,
    playing: bool,
    speed: f64,
}

impl Clock {
    fn time(&self, now: f64) -> f64 {
        if self.playing {
            self.media + (now - self.wall).max(0.0) * self.speed
        } else {
            self.media
        }
    }
    fn set(&mut self, now: f64, media: f64) {
        self.media = media;
        self.wall = now;
    }
    fn play(&mut self, now: f64) {
        if !self.playing {
            self.wall = now;
            self.playing = true;
        }
    }
    fn pause(&mut self, now: f64) {
        if self.playing {
            self.media = self.time(now);
            self.playing = false;
        }
    }
    fn set_speed(&mut self, now: f64, speed: f64) {
        self.media = self.time(now);
        self.wall = now;
        self.speed = speed;
    }
}

/// A decoded frame and its index in the video.
pub struct Frame {
    pub index: u64,
    pub image: Arc<SourceImage>,
}

enum Poll {
    Frame(Frame),
    Empty,
    Ended,
}

#[cfg(not(target_arch = "wasm32"))]
use native::Decoder;
#[cfg(not(target_arch = "wasm32"))]
pub use native::{find_program, probe, tool_command};

#[cfg(not(target_arch = "wasm32"))]
mod native {
    use std::collections::VecDeque;
    use std::io::{BufRead, BufReader, Read};
    use std::path::{Path, PathBuf};
    use std::process::{Child, Command, Stdio};
    use std::sync::mpsc::{sync_channel, Receiver, TryRecvError};
    use std::sync::{Arc, Mutex};

    use super::{parse_probe, Frame, Poll, SourceImage, VideoInfo};

    /// A command for an external tool. On Windows the app uses the GUI subsystem, so without
    /// `CREATE_NO_WINDOW` every ffmpeg/ffprobe launch would flash a console window.
    pub fn tool_command(program: impl AsRef<std::ffi::OsStr>) -> Command {
        #[allow(unused_mut)]
        let mut cmd = Command::new(program);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }
        cmd
    }

    /// Finds an external tool: `DITHERGL_<NAME>` (e.g. `DITHERGL_FFMPEG`), then `PATH`, then the
    /// usual install folders (apps started from a desktop often get a minimal `PATH`).
    pub fn find_program(name: &str) -> Option<PathBuf> {
        if let Some(p) = std::env::var_os(format!("DITHERGL_{}", name.to_ascii_uppercase())) {
            let p = PathBuf::from(p);
            if p.is_file() {
                return Some(p);
            }
        }
        let exe = if cfg!(windows) { format!("{name}.exe") } else { name.to_owned() };
        let path = std::env::var_os("PATH").unwrap_or_default();
        std::env::split_paths(&path)
            .chain(["/opt/homebrew/bin", "/usr/local/bin", "/usr/bin"].into_iter().map(PathBuf::from))
            .map(|dir| dir.join(&exe))
            .find(|p| p.is_file())
    }

    /// Runs `ffprobe` on `file` (blocking; call it from a job).
    pub fn probe(file: &str) -> Result<VideoInfo, String> {
        let ffprobe = find_program("ffprobe").ok_or("ffprobe was not found (install ffmpeg to play videos)")?;
        let out = tool_command(ffprobe)
            .args(["-v", "error", "-select_streams", "v:0", "-show_streams", "-show_format", "-of", "json"])
            .arg(file)
            .stdin(Stdio::null())
            .output()
            .map_err(|e| format!("ffprobe failed to start: {e}"))?;
        if !out.status.success() {
            return Err(format!("ffprobe could not read {file}: {}", String::from_utf8_lossy(&out.stderr).trim()));
        }
        let json: serde_json::Value =
            serde_json::from_slice(&out.stdout).map_err(|e| format!("unexpected ffprobe output: {e}"))?;
        parse_probe(&json)
    }

    /// Lines of ffmpeg's stderr kept for error messages.
    const STDERR_LINES: usize = 20;
    /// Decoded frames buffered ahead of the media clock (bounded by memory, 2..=8 frames).
    const BUFFER_BYTES: usize = 32 << 20;

    /// An `ffmpeg` child writing RGB24 frames, and the thread that reads them.
    pub struct Decoder {
        child: Child,
        rx: Receiver<Frame>,
        stderr: Arc<Mutex<VecDeque<String>>>,
    }

    impl Decoder {
        /// Starts decoding at frame `start`.
        pub fn spawn(ffmpeg: &Path, file: &str, info: &VideoInfo, start: u64) -> Result<Self, String> {
            let (w, h) = (info.width, info.height);
            let frame_bytes = w as usize * h as usize * 3;
            let mut cmd = tool_command(ffmpeg);
            cmd.args(["-hide_banner", "-nostats", "-loglevel", "error", "-nostdin"]);
            if start > 0 {
                // Half a frame early, so rounding in the stream timestamps can't skip frame `start`.
                let at = ((start as f64 - 0.5) / info.fps).max(0.0);
                cmd.arg("-ss").arg(format!("{at:.6}"));
            }
            cmd.arg("-i")
                .arg(file)
                .args(["-map", "0:v:0", "-an", "-sn", "-dn"])
                // The player times frames by `info.fps`. Without this ffmpeg picks its own constant
                // rate for variable-frame-rate files, which then play too slowly.
                .args(["-r", &format!("{:.6}", info.fps)])
                .args(["-f", "rawvideo", "-pix_fmt", "rgb24", "-"])
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped());
            let mut child = cmd.spawn().map_err(|e| format!("ffmpeg failed to start: {e}"))?;
            let mut stdout = child.stdout.take().ok_or("ffmpeg has no stdout")?;
            let stderr_pipe = child.stderr.take().ok_or("ffmpeg has no stderr")?;

            let capacity = (BUFFER_BYTES / frame_bytes.max(1)).clamp(2, 8);
            let (tx, rx) = sync_channel::<Frame>(capacity);
            let spawned = std::thread::Builder::new().name("video-decode".into()).spawn(move || {
                let mut index = start;
                loop {
                    let mut rgb = vec![0u8; frame_bytes];
                    if stdout.read_exact(&mut rgb).is_err() {
                        break; // end of stream, or the process was killed
                    }
                    let image = Arc::new(SourceImage { width: w, height: h, rgb });
                    if tx.send(Frame { index, image }).is_err() {
                        break; // the player went away
                    }
                    index += 1;
                }
            });
            let stderr = Arc::new(Mutex::new(VecDeque::new()));
            let tail = stderr.clone();
            let drained = std::thread::Builder::new().name("video-stderr".into()).spawn(move || {
                for line in BufReader::new(stderr_pipe).lines().map_while(Result::ok) {
                    if let Ok(mut t) = tail.lock() {
                        if t.len() == STDERR_LINES {
                            t.pop_front();
                        }
                        t.push_back(line);
                    }
                }
            });
            let decoder = Self { child, rx, stderr };
            spawned.and(drained).map_err(|e| format!("could not start the decoder thread: {e}"))?;
            Ok(decoder)
        }

        pub(super) fn poll(&self) -> Poll {
            match self.rx.try_recv() {
                Ok(frame) => Poll::Frame(frame),
                Err(TryRecvError::Empty) => Poll::Empty,
                Err(TryRecvError::Disconnected) => Poll::Ended,
            }
        }

        pub fn error_text(&self) -> String {
            self.stderr.lock().map(|t| t.iter().cloned().collect::<Vec<_>>().join("\n")).unwrap_or_default()
        }
    }

    impl Drop for Decoder {
        fn drop(&mut self) {
            // Killing closes the pipe, which ends the reader thread; dropping `rx` right after
            // unblocks it if it is waiting on a full channel.
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

#[cfg(target_arch = "wasm32")]
pub fn probe(_file: &str) -> Result<VideoInfo, String> {
    Err("video playback is not available in the web build".into())
}

#[cfg(target_arch = "wasm32")]
struct Decoder;

#[cfg(target_arch = "wasm32")]
impl Decoder {
    fn spawn(_ffmpeg: &std::path::Path, _file: &str, _info: &VideoInfo, _start: u64) -> Result<Self, String> {
        Err("video playback is not available in the web build".into())
    }
    fn poll(&self) -> Poll {
        Poll::Ended
    }
    fn error_text(&self) -> String {
        String::new()
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn ffmpeg_program() -> Result<std::path::PathBuf, String> {
    find_program("ffmpeg").ok_or_else(|| "ffmpeg was not found (install ffmpeg to play videos)".to_owned())
}

#[cfg(target_arch = "wasm32")]
fn ffmpeg_program() -> Result<std::path::PathBuf, String> {
    Err("video playback is not available in the web build".into())
}

/// What one tick of playback produced.
#[derive(Default)]
struct Advance {
    frame: Option<Frame>,
    ended: bool,
    restart: bool,
    error: Option<String>,
}

/// The open video.
struct Playback {
    name: String,
    file: String,
    ffmpeg: std::path::PathBuf,
    info: VideoInfo,
    decoder: Option<Decoder>,
    /// Frame index the current decoder started at.
    start: u64,
    /// Decoded, but not due yet.
    pending: Option<Frame>,
    /// Index of the frame on screen.
    shown: Option<u64>,
    /// The frame on screen, for the adaptive palette.
    image: Option<Arc<SourceImage>>,
    /// Highest index received from the current decoder.
    last_seen: Option<u64>,
    clock: Clock,
    /// The decoder was (re)started: the clock re-anchors on its first frame, so decoder start-up
    /// time does not skip frames.
    priming: bool,
    /// The decoder has delivered its last frame.
    eof: bool,
    /// Reached the end without looping.
    ended: bool,
}

impl Playback {
    fn last_index(&self) -> Option<u64> {
        let fps = self.info.fps;
        self.info
            .frames
            .map(|n| n.saturating_sub(1))
            .or_else(|| self.info.duration.map(|d| frame_at(d, fps).saturating_sub(1)))
    }

    fn restart_decoder(&mut self, start: u64) -> Result<(), String> {
        self.decoder = None; // stop the old process first
        self.pending = None;
        self.last_seen = None;
        self.eof = false;
        self.ended = false;
        self.priming = true;
        self.start = start;
        self.decoder = Some(Decoder::spawn(&self.ffmpeg, &self.file, &self.info, start)?);
        Ok(())
    }

    fn seek(&mut self, now: f64, time: f64) -> Result<(), String> {
        let mut index = frame_at(time, self.info.fps);
        if let Some(last) = self.last_index() {
            index = index.min(last);
        }
        self.clock.set(now, index as f64 / self.info.fps);
        self.restart_decoder(index)
    }

    fn time(&self, now: f64) -> f64 {
        let t = self.clock.time(now);
        self.info.duration.map_or(t, |d| t.min(d))
    }

    fn advance(&mut self, now: f64, looping: bool) -> Advance {
        let mut out = Advance::default();
        let fps = self.info.fps;
        let Some(decoder) = self.decoder.as_ref() else { return out };
        if self.priming {
            match decoder.poll() {
                Poll::Frame(f) => {
                    self.clock.set(now, f.index as f64 / fps);
                    self.priming = false;
                    self.last_seen = Some(f.index);
                    out.frame = Some(f);
                }
                Poll::Empty => return out,
                Poll::Ended if self.start == 0 => {
                    let detail = decoder.error_text();
                    out.error = Some(if detail.is_empty() {
                        format!("ffmpeg decoded no frames from {}", self.name)
                    } else {
                        format!("ffmpeg could not decode {}: {detail}", self.name)
                    });
                    self.decoder = None;
                    return out;
                }
                Poll::Ended => {
                    // Seeked past the real end: treat it as the end.
                    self.priming = false;
                    self.eof = true;
                }
            }
        }
        let t = self.clock.time(now);
        let due = frame_at(t, fps);
        while !self.eof || self.pending.is_some() {
            let frame = match self.pending.take() {
                Some(f) => f,
                None => match decoder.poll() {
                    Poll::Frame(f) => f,
                    Poll::Empty => break,
                    Poll::Ended => {
                        self.eof = true;
                        break;
                    }
                },
            };
            self.last_seen = Some(self.last_seen.map_or(frame.index, |s| s.max(frame.index)));
            if frame.index <= due {
                out.frame = Some(frame);
            } else {
                self.pending = Some(frame);
                break;
            }
        }
        if self.eof && self.pending.is_none() && !self.ended {
            let end = self.last_seen.map_or(self.start as f64 / fps, |i| (i + 1) as f64 / fps);
            if t >= end {
                if let Some(last) = self.last_seen {
                    // The real length, which beats the container's estimate.
                    self.info.frames = Some(last + 1);
                    self.info.duration = Some((last + 1) as f64 / fps);
                }
                if looping {
                    out.restart = true;
                } else {
                    self.clock.pause(now);
                    self.clock.media = end;
                    self.ended = true;
                    out.ended = true;
                }
            }
        }
        out
    }
}

pub struct VideoService {
    playback: Option<Playback>,
    /// The video playing in the browser (web build).
    #[cfg(target_arch = "wasm32")]
    web: Option<WebVideo>,
    /// Name of the video being probed.
    loading: Option<String>,
    /// Bumped on every open and close, so a stale probe result is ignored.
    generation: u64,
    looping: bool,
    speed: f64,
    /// Kernel time of the last tick, for typed status reads.
    now: f64,
}

impl Default for VideoService {
    fn default() -> Self {
        Self {
            playback: None,
            #[cfg(target_arch = "wasm32")]
            web: None,
            loading: None,
            generation: 0,
            looping: true,
            speed: 1.0,
            now: 0.0,
        }
    }
}

impl VideoService {
    pub fn new() -> Self {
        Self::default()
    }

    /// The frame on screen, while a video is open.
    pub fn current_image(&self) -> Option<Arc<SourceImage>> {
        #[cfg(target_arch = "wasm32")]
        if let Some(v) = &self.web {
            return v.last.clone();
        }
        self.playback.as_ref()?.image.clone()
    }

    /// A paused video showing `image`, without a decoder.
    #[cfg(test)]
    pub(crate) fn showing(image: Arc<SourceImage>) -> Self {
        let info = VideoInfo {
            width: image.width,
            height: image.height,
            fps: 10.0,
            duration: None,
            frames: None,
            aspect: 1.0,
        };
        let playback = Playback {
            name: "test".into(),
            file: String::new(),
            ffmpeg: Default::default(),
            info,
            decoder: None,
            start: 0,
            pending: None,
            shown: Some(0),
            image: Some(image),
            last_seen: None,
            clock: Clock { media: 0.0, wall: 0.0, playing: false, speed: 1.0 },
            priming: false,
            eof: false,
            ended: false,
        };
        Self { playback: Some(playback), ..Self::default() }
    }

    pub fn is_active(&self) -> bool {
        #[cfg(target_arch = "wasm32")]
        if self.web.as_ref().is_some_and(|v| v.opened) {
            return true;
        }
        self.playback.is_some()
    }

    pub fn is_playing(&self) -> bool {
        #[cfg(target_arch = "wasm32")]
        if let Some(v) = self.web.as_ref().filter(|v| v.opened) {
            return v.player.playing();
        }
        self.playback.as_ref().is_some_and(|p| p.clock.playing)
    }

    /// The `video_status` reply, at the last tick's time.
    pub fn status(&self) -> Value {
        self.status_at(self.now)
    }

    fn status_at(&self, now: f64) -> Value {
        #[cfg(target_arch = "wasm32")]
        if let Some(v) = self.web.as_ref().filter(|v| v.opened) {
            return v.status(self.looping, self.speed);
        }
        match &self.playback {
            None => json!({
                "active": false, "loading": self.loading, "name": Value::Null, "file": Value::Null,
                "playing": false, "loop": self.looping, "speed": self.speed, "ended": false,
                "time": 0.0, "duration": 0.0, "fps": 0.0, "frame": 0, "frames": 0,
                "width": 0, "height": 0, "aspect": 1.0,
            }),
            Some(p) => json!({
                "active": true, "loading": Value::Null, "name": p.name, "file": p.file,
                "playing": p.clock.playing, "loop": self.looping, "speed": self.speed, "ended": p.ended,
                "time": p.time(now), "duration": p.info.duration.unwrap_or(0.0), "fps": p.info.fps,
                "frame": p.shown.unwrap_or(0), "frames": p.info.frames.unwrap_or(0),
                "width": p.info.width, "height": p.info.height, "aspect": p.info.aspect,
            }),
        }
    }

    fn notice(cx: &mut Context<'_>, level: &str, text: impl Into<String>) {
        cx.publish("notice", json!({"level": level, "text": text.into()}));
    }

    /// Releases the decoder and forgets the video (and any probe in flight).
    fn close(&mut self, cx: &mut Context<'_>) {
        self.generation += 1;
        self.loading = None;
        if let Some(p) = self.playback.take() {
            log::info!("video closed: {}", p.name);
            cx.publish("video.closed", json!({"name": p.name}));
        }
        #[cfg(target_arch = "wasm32")]
        if let Some(v) = self.web.take() {
            log::info!("video closed: {}", v.name);
            cx.publish("video.closed", json!({"name": v.name}));
        }
    }

    fn open(&mut self, cx: &mut Context<'_>, event: &Event) {
        self.close(cx);
        let name = event.data["name"].as_str().unwrap_or("video").to_owned();
        #[cfg(target_arch = "wasm32")]
        self.open_web(cx, name, event);
        #[cfg(not(target_arch = "wasm32"))]
        self.open_file(cx, name, &event.data);
    }

    /// Probes the file with ffprobe (in a job); `video.probed` finishes the open.
    #[cfg(not(target_arch = "wasm32"))]
    fn open_file(&mut self, cx: &mut Context<'_>, name: String, data: &Value) {
        let Some(file) = data["file"].as_str().map(str::to_owned) else {
            Self::notice(cx, "error", format!("Cannot play {name}: video needs a local file"));
            return;
        };
        self.loading = Some(name.clone());
        let generation = self.generation;
        cx.spawn("video.probed", move || {
            let (info, error) = match probe(&file) {
                Ok(info) => (json!(info), Value::Null),
                Err(e) => (Value::Null, json!(e)),
            };
            Ok((json!({"generation": generation, "name": name, "file": file, "info": info, "error": error}), None))
        });
    }

    fn opened(&mut self, cx: &mut Context<'_>, data: &Value) {
        if data["generation"].as_u64() != Some(self.generation) {
            return; // superseded by another open or a close
        }
        self.loading = None;
        let name = data["name"].as_str().unwrap_or_default().to_owned();
        let file = data["file"].as_str().unwrap_or_default().to_owned();
        let info = match (data["error"].as_str(), serde_json::from_value::<ProbeInfo>(data["info"].clone())) {
            (None, Ok(i)) => i.into_info(),
            (err, _) => {
                let err = err.unwrap_or("unreadable probe result");
                log::error!("video {name}: {err}");
                Self::notice(cx, "error", format!("Cannot play {name}: {err}"));
                return;
            }
        };
        let ffmpeg = match ffmpeg_program() {
            Ok(p) => p,
            Err(e) => {
                Self::notice(cx, "error", format!("Cannot play {name}: {e}"));
                return;
            }
        };
        let now = cx.now();
        let mut p = Playback {
            name: name.clone(),
            file,
            ffmpeg,
            info,
            decoder: None,
            start: 0,
            pending: None,
            shown: None,
            image: None,
            last_seen: None,
            // Plays at once (Python loaded paused, and its play hotkey was broken).
            clock: Clock { media: 0.0, wall: now, playing: true, speed: self.speed },
            priming: true,
            eof: false,
            ended: false,
        };
        if let Err(e) = p.restart_decoder(0) {
            log::error!("video {name}: {e}");
            Self::notice(cx, "error", format!("Cannot play {name}: {e}"));
            return;
        }
        log::info!(
            "video opened: {name} {}x{} @ {:.2} fps, {:.2} s",
            p.info.width,
            p.info.height,
            p.info.fps,
            p.info.duration.unwrap_or(0.0)
        );
        self.playback = Some(p);
        cx.publish("video.opened", self.status_at(now));
        cx.wake();
    }

    fn control(&mut self, cx: &mut Context<'_>, p: &Value) -> Result<(), Error> {
        let action = p["action"].as_str().unwrap_or_default();
        if action == "toggle_loop" {
            self.looping = !self.looping;
            #[cfg(target_arch = "wasm32")]
            if let Some(v) = &self.web {
                v.player.set_looping(self.looping);
            }
            return Ok(());
        }
        if action == "speed" {
            let speed = p["speed"].as_f64().ok_or_else(|| Error::invalid("action 'speed' needs 'speed'"))?;
            self.speed = speed.clamp(MIN_SPEED, MAX_SPEED);
            if let Some(pb) = self.playback.as_mut() {
                pb.clock.set_speed(cx.now(), self.speed);
            }
            #[cfg(target_arch = "wasm32")]
            if let Some(v) = &self.web {
                v.player.set_speed(self.speed);
            }
            return Ok(());
        }
        #[cfg(target_arch = "wasm32")]
        let result = self.control_web(cx, action, p);
        #[cfg(not(target_arch = "wasm32"))]
        let result = self.control_ffmpeg(cx, action, p);
        result
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn control_ffmpeg(&mut self, cx: &mut Context<'_>, action: &str, p: &Value) -> Result<(), Error> {
        let now = cx.now();
        let Some(pb) = self.playback.as_mut() else {
            return Err(match &self.loading {
                Some(name) => Error::failed(format!("Video {name} is still loading")),
                None => Error::failed("No video is loaded"),
            });
        };
        let result = match action {
            "play" => play(pb, now),
            "pause" => {
                pb.clock.pause(now);
                Ok(())
            }
            "toggle" if pb.clock.playing => {
                pb.clock.pause(now);
                Ok(())
            }
            "toggle" => play(pb, now),
            "restart" => pb.seek(now, 0.0).map(|_| pb.clock.play(now)),
            "stop" => {
                pb.clock.pause(now);
                pb.seek(now, 0.0)
            }
            "seek" => {
                let t = p["time"].as_f64().ok_or_else(|| Error::invalid("action 'seek' needs 'time'"))?;
                pb.seek(now, t)
            }
            other => return Err(Error::invalid(format!("unknown action '{other}'"))),
        };
        if let Err(e) = result {
            let name = pb.name.clone();
            self.close(cx);
            Self::notice(cx, "error", format!("Video {name} stopped: {e}"));
            return Err(Error::failed(e));
        }
        cx.wake();
        Ok(())
    }
}

/// Play; at the end of a non-looping video, play from the start again.
fn play(pb: &mut Playback, now: f64) -> Result<(), String> {
    if pb.ended {
        pb.seek(now, 0.0)?;
    }
    pb.clock.play(now);
    Ok(())
}

/// `VideoInfo` as it travels through the probe job's JSON.
#[derive(serde::Deserialize)]
struct ProbeInfo {
    width: u32,
    height: u32,
    fps: f64,
    duration: Option<f64>,
    frames: Option<u64>,
    aspect: f32,
}

impl ProbeInfo {
    fn into_info(self) -> VideoInfo {
        let ProbeInfo { width, height, fps, duration, frames, aspect } = self;
        VideoInfo { width, height, fps, duration, frames, aspect }
    }
}

impl Service for VideoService {
    fn name(&self) -> &'static str {
        "video"
    }

    fn commands(&self) -> Vec<CommandSpec> {
        vec![
            CommandSpec::new(
                "video_control",
                "Control the playing video: play, pause, toggle, restart, stop (pause and rewind), toggle_loop, \
                 seek (to 'time' seconds) or speed (set 'speed', 0.1 to 4).",
            )
            .arg(
                "action",
                json!({"type": "string", "enum": ["play", "pause", "toggle", "restart", "stop", "toggle_loop", "seek", "speed"]}),
            )
            .param("time", json!({"type": "number", "minimum": 0}))
            .param("speed", json!({"type": "number", "minimum": MIN_SPEED, "maximum": MAX_SPEED})),
            CommandSpec::new(
                "video_status",
                "The open video: name, playing, loop, speed, time, duration, fps, frame, frames, width, height, aspect.",
            )
            .read_only(),
        ]
    }

    fn handle(&mut self, cx: &mut Context<'_>, method: &str, p: Value) -> Result<Value, Error> {
        match method {
            "video_control" => {
                self.control(cx, &p)?;
                Ok(self.status_at(cx.now()))
            }
            "video_status" => Ok(self.status_at(cx.now())),
            _ => Err(Error::not_found(method.to_owned())),
        }
    }

    fn subscriptions(&self) -> Vec<&'static str> {
        vec!["source.video", "source.loaded", "shader.loaded"]
    }

    fn on_event(&mut self, cx: &mut Context<'_>, event: &Event) {
        match event.topic.as_str() {
            "source.video" => self.open(cx, event),
            "source.loaded" | "shader.loaded" => self.close(cx),
            "video.probed" => {
                if let Some(err) = &event.error {
                    // Only a panicking job lands here; probe errors travel in the data.
                    self.loading = None;
                    Self::notice(cx, "error", format!("Cannot play video: {}", err.message));
                } else {
                    self.opened(cx, &event.data);
                }
            }
            _ => {}
        }
    }

    fn tick(&mut self, cx: &mut Context<'_>) {
        let now = cx.now();
        self.now = now;
        #[cfg(target_arch = "wasm32")]
        self.tick_web(cx);
        let looping = self.looping;
        let Some(pb) = self.playback.as_mut() else { return };
        let step = pb.advance(now, looping);
        if let Some(frame) = step.frame {
            pb.shown = Some(frame.index);
            pb.image = Some(frame.image.clone());
            let img = &frame.image;
            cx.publish_with(
                "source.frame",
                json!({
                    "name": pb.name, "width": img.width, "height": img.height, "aspect": pb.info.aspect,
                    "frame": frame.index, "time": frame.index as f64 / pb.info.fps,
                }),
                frame.image.clone() as Attachment,
            );
        }
        let mut error = step.error;
        if step.restart {
            error = pb.restart_decoder(0).err();
        }
        if step.ended {
            cx.publish("video.ended", json!({"name": pb.name}));
        }
        if let Some(e) = error {
            let name = pb.name.clone();
            log::error!("video {name}: {e}");
            self.close(cx);
            Self::notice(cx, "error", format!("Video {name} stopped: {e}"));
            return;
        }
        if pb.clock.playing || pb.priming {
            cx.wake();
        }
    }
}

/// The web player (see the module docs).
#[cfg(target_arch = "wasm32")]
mod web {
    use std::sync::Arc;

    use dither_kernel::{json, Attachment, Context, Error, Event, Value};

    use super::{frame_at, VideoService, DEFAULT_FPS};
    use crate::services::assets::{AssetBytes, SourceImage};
    use crate::web::media::VideoPlayer;

    pub(super) struct WebVideo {
        pub name: String,
        pub player: VideoPlayer,
        /// Metadata arrived and `video.opened` was published.
        pub opened: bool,
        ended_reported: bool,
        /// Index of the frame on screen.
        frame: u64,
        /// The last frame published, whose buffer is reused once the host is done with it.
        pub last: Option<Arc<SourceImage>>,
    }

    impl WebVideo {
        fn fps(&self) -> f64 {
            self.player.fps(DEFAULT_FPS)
        }

        pub fn status(&self, looping: bool, speed: f64) -> Value {
            let (w, h) = self.player.size();
            let fps = self.fps();
            let duration = self.player.duration();
            json!({
                "active": true, "loading": Value::Null, "name": self.name, "file": Value::Null,
                "playing": self.player.playing(), "loop": looping, "speed": speed,
                "ended": self.player.ended(), "time": self.player.time(),
                "duration": duration.unwrap_or(0.0), "fps": fps, "frame": self.frame,
                "frames": duration.map_or(0, |d| (d * fps).round() as u64),
                "width": w, "height": h, "aspect": w as f32 / h.max(1) as f32,
                "error": self.player.play_error(),
            })
        }
    }

    impl VideoService {
        pub(super) fn open_web(&mut self, cx: &mut Context<'_>, name: String, event: &Event) {
            let Some(bytes) = event.get::<AssetBytes>() else {
                Self::notice(cx, "error", format!("Cannot play {name}: no video data"));
                return;
            };
            match VideoPlayer::open(&bytes.bytes, bytes.mime, self.looping, self.speed) {
                Ok(player) => {
                    self.loading = Some(name.clone());
                    self.web =
                        Some(WebVideo { name, player, opened: false, ended_reported: false, frame: 0, last: None });
                    cx.wake();
                }
                Err(e) => {
                    log::error!("video {name}: {e}");
                    Self::notice(cx, "error", format!("Cannot play {name}: {e}"));
                }
            }
        }

        pub(super) fn tick_web(&mut self, cx: &mut Context<'_>) {
            let Some(v) = self.web.as_mut() else { return };
            if let Some(e) = v.player.error() {
                let name = v.name.clone();
                log::error!("video {name}: {e}");
                self.close(cx);
                Self::notice(cx, "error", format!("Cannot play {name}: {e}"));
                return;
            }
            if !v.opened {
                if !v.player.ready() {
                    cx.wake();
                    return;
                }
                // Plays at once, like the desktop player.
                v.opened = true;
                v.player.play();
                self.loading = None;
                let (w, h) = v.player.size();
                log::info!("video opened: {} {w}x{h}, {:.2} s", v.name, v.player.duration().unwrap_or(0.0));
                let status = v.status(self.looping, self.speed);
                cx.publish("video.opened", status);
            }
            let v = self.web.as_mut().expect("checked above");
            let reuse = v.last.take().and_then(|a| Arc::try_unwrap(a).ok()).map(|img| img.rgb);
            match v.player.grab(reuse) {
                Ok(Some((width, height, rgb))) => {
                    let time = v.player.time();
                    let fps = v.fps();
                    v.frame = frame_at(time, fps);
                    let (w, h) = v.player.size();
                    let image = Arc::new(SourceImage { width, height, rgb });
                    v.last = Some(image.clone());
                    cx.publish_with(
                        "source.frame",
                        json!({
                            "name": v.name, "width": width, "height": height,
                            "aspect": w as f32 / h.max(1) as f32, "frame": v.frame, "time": time,
                        }),
                        image as Attachment,
                    );
                }
                Ok(None) => {}
                Err(e) => log::warn!("video {}: frame readback failed: {e}", v.name),
            }
            let ended = v.player.ended();
            if ended && !v.ended_reported {
                cx.publish("video.ended", json!({"name": v.name}));
            }
            v.ended_reported = ended;
            if v.player.playing() {
                cx.wake();
            }
        }

        pub(super) fn control_web(&mut self, cx: &mut Context<'_>, action: &str, p: &Value) -> Result<(), Error> {
            let Some(v) = self.web.as_ref().filter(|v| v.opened) else {
                return Err(match &self.loading {
                    Some(name) => Error::failed(format!("Video {name} is still loading")),
                    None => Error::failed("No video is loaded"),
                });
            };
            let player = &v.player;
            match action {
                // At the end of a non-looping video, play() starts over.
                "play" => player.play(),
                "pause" => player.pause(),
                "toggle" if player.playing() => player.pause(),
                "toggle" => player.play(),
                "restart" => {
                    player.seek(0.0);
                    player.play();
                }
                "stop" => {
                    player.pause();
                    player.seek(0.0);
                }
                "seek" => {
                    let t = p["time"].as_f64().ok_or_else(|| Error::invalid("action 'seek' needs 'time'"))?;
                    player.seek(t);
                }
                other => return Err(Error::invalid(format!("unknown action '{other}'"))),
            }
            cx.wake();
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_ffprobe_json() {
        let v = json!({
            "streams": [{"width": 64, "height": 48, "avg_frame_rate": "10/1", "r_frame_rate": "10/1",
                          "nb_frames": "10", "duration": "1.000000", "sample_aspect_ratio": "1:1"}],
            "format": {"duration": "1.000000"}
        });
        let info = parse_probe(&v).unwrap();
        assert_eq!(
            (info.width, info.height, info.fps, info.frames, info.duration),
            (64, 48, 10.0, Some(10), Some(1.0))
        );
        assert!((info.aspect - 4.0 / 3.0).abs() < 1e-6);
    }

    #[test]
    fn probe_falls_back_on_bad_rates_and_handles_rotation_and_sar() {
        // fps 0/0 (Python divided by zero), no nb_frames, anamorphic pixels, rotated 90 degrees.
        let v = json!({
            "streams": [{"width": 720, "height": 480, "avg_frame_rate": "0/0", "r_frame_rate": "0/0",
                          "sample_aspect_ratio": "32:27", "side_data_list": [{"rotation": -90}]}],
            "format": {"duration": "2.0"}
        });
        let info = parse_probe(&v).unwrap();
        assert_eq!(info.fps, DEFAULT_FPS);
        assert_eq!((info.width, info.height), (480, 720));
        assert_eq!(info.frames, Some(60));
        let display = 720.0 * 32.0 / 27.0 / 480.0;
        assert!((info.aspect as f64 - 1.0 / display).abs() < 1e-6);
        assert!(parse_probe(&json!({"streams": []})).is_err());
        let ntsc =
            json!({"streams": [{"width": 2, "height": 2, "avg_frame_rate": "30000/1001", "tags": {"rotate": "180"}}]});
        let info = parse_probe(&ntsc).unwrap();
        assert!((info.fps - 29.97).abs() < 0.01);
        assert_eq!((info.width, info.height, info.frames, info.duration), (2, 2, None, None));
    }

    #[test]
    fn clock_runs_at_speed_and_freezes_when_paused() {
        let mut c = Clock { media: 0.0, wall: 10.0, playing: true, speed: 1.0 };
        assert_eq!(c.time(11.5), 1.5);
        c.set_speed(12.0, 2.0);
        assert_eq!(c.time(13.0), 4.0);
        c.pause(13.0);
        assert_eq!(c.time(20.0), 4.0);
        c.play(20.0);
        assert_eq!(c.time(20.5), 5.0);
        assert_eq!(frame_at(0.3, 10.0), 3); // 0.3 * 10 is 2.9999999999999996
        assert_eq!(frame_at(-1.0, 10.0), 0);
    }

    /// A clip whose first half has 10 frames per second and the second half 60. Needs ffmpeg.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn variable_frame_rate_decodes_at_the_rate_the_player_uses() {
        let Some(ffmpeg) = find_program("ffmpeg").filter(|_| find_program("ffprobe").is_some()) else {
            eprintln!("skipped: ffmpeg not found");
            return;
        };
        let file = std::env::temp_dir().join(format!("dithergl-vfr-{}.mkv", std::process::id()));
        let made = tool_command(&ffmpeg)
            .args(["-v", "error", "-y", "-f", "lavfi", "-i", "testsrc=size=64x64:rate=60:duration=4"])
            .args(["-vf", "select='if(lt(t,2),not(mod(n,6)),1)'", "-fps_mode", "vfr", "-c:v", "ffv1"])
            .arg(&file)
            .status()
            .unwrap();
        assert!(made.success());
        let path = file.to_string_lossy().into_owned();
        let mut info = probe(&path).unwrap();
        // Matroska stores no average rate for this clip: use the real one, as MP4 reports it.
        info.fps = 35.0;
        let decoder = Decoder::spawn(&ffmpeg, &path, &info, 0).unwrap();
        let mut frames = 0;
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        loop {
            match decoder.poll() {
                Poll::Frame(_) => frames += 1,
                Poll::Empty => {
                    assert!(std::time::Instant::now() < deadline, "decoder hangs");
                    std::thread::sleep(std::time::Duration::from_millis(1));
                }
                Poll::Ended => break,
            }
        }
        let _ = std::fs::remove_file(&file);
        assert!((138..=142).contains(&frames), "4 s at 35 fps is 140 frames, got {frames}");
    }

    #[test]
    fn a_video_stays_open_until_the_new_shader_compiled() {
        let mut k = dither_kernel::Kernel::new();
        k.register(VideoService::showing(Arc::new(SourceImage { width: 1, height: 1, rgb: vec![0; 3] })));
        let active = |k: &dither_kernel::Kernel| k.service::<VideoService>().unwrap().is_active();
        k.publish("source.shader", json!({}));
        k.pump(0.0);
        assert!(active(&k), "the shader may still fail");
        k.publish("shader.loaded", json!({}));
        k.pump(0.1);
        assert!(!active(&k));
    }
}
