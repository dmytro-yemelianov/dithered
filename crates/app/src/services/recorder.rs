//! `recorder` service: records the canvas to `demo_recordings/` as MP4, GIF or PNG frames
//! (Python `RecordingManager`, the recording facade and panel, and the API `recording` command).
//!
//! The host owns the GPU. Every frame it asks [`RecorderService::capture_due`] and, when that is
//! true, reads the canvas back and publishes `display.frame` {width, height, time} with an
//! `Arc<CapturedFrame>`. The recorder paces frames to the target rate ([`pace_capture`]:
//! duplicates after slow frames, skips while ahead) and hands them to a writer thread that pipes
//! them into `ffmpeg` (or saves PNGs), so the frame loop never blocks on the encoder. Stopping
//! closes the queue and the writer finalises the file in the background; dropping the service
//! (app exit) waits for that, so a recording in progress is never lost.
//!
//! On the web there is no ffmpeg and no filesystem: frames go onto an offscreen canvas whose
//! `captureStream()` feeds a `MediaRecorder` (MP4/H.264 where the browser can record it, else
//! WebM/VP9 or VP8), which records in real time, and stopping downloads the file through a
//! temporary `<a download>` as `recording_<stamp>.mp4` (or `.webm`). Only the `mp4` format
//! records there; `gif`, `png_sequence` and the `frames` mode report that they need the desktop
//! app. `output_dir` does not apply (the browser picks the download folder).
//!
//! Events in: `display.frame`. Events out: `recording.changed` (the `recording_status` shape) and
//! `notice` {level, text} on start, save and failure.

// The ffmpeg and PNG writers are native-only; on wasm `MediaRecorder` takes their place.
#![cfg_attr(target_arch = "wasm32", allow(dead_code))]

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{mpsc, Arc, Mutex};

use dither_kernel::{json, CommandSpec, Context, Error, Event, Service, Value};
use serde::Serialize;

/// Canvas pixels read back by the host: RGB8 rows, top row first.
pub struct CapturedFrame {
    pub width: u32,
    pub height: u32,
    pub rgb: Vec<u8>,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct QualityPreset {
    pub key: &'static str,
    pub name: &'static str,
    /// Output size relative to the captured canvas.
    pub scale_factor: f64,
    /// 0..100, mapped to the x264 CRF.
    pub compression_quality: u32,
    pub color_depth: u32,
    /// Keep one frame of every `frame_skip + 1` (lowers the output rate).
    pub frame_skip: u32,
}

impl QualityPreset {
    /// x264 CRF: `int(51 - q * 0.51)`.
    pub fn crf(&self) -> i32 {
        (51.0 - self.compression_quality as f64 * 0.51) as i32
    }
}

pub const QUALITY_PRESETS: [QualityPreset; 4] = [
    QualityPreset {
        key: "low",
        name: "Low (Small File)",
        scale_factor: 0.5,
        compression_quality: 60,
        color_depth: 24,
        frame_skip: 2,
    },
    QualityPreset {
        key: "medium",
        name: "Medium",
        scale_factor: 0.75,
        compression_quality: 75,
        color_depth: 24,
        frame_skip: 1,
    },
    QualityPreset {
        key: "high",
        name: "High",
        scale_factor: 1.0,
        compression_quality: 85,
        color_depth: 24,
        frame_skip: 0,
    },
    QualityPreset {
        key: "ultra",
        name: "Ultra (Large File)",
        scale_factor: 1.0,
        compression_quality: 95,
        color_depth: 32,
        frame_skip: 0,
    },
];
pub const FORMATS: [&str; 3] = ["mp4", "gif", "png_sequence"];
pub const MODES: [&str; 2] = ["ffmpeg", "frames"];

/// The preset for `key` (`high` if unknown).
pub fn preset(key: &str) -> &'static QualityPreset {
    QUALITY_PRESETS.iter().find(|p| p.key == key).unwrap_or(&QUALITY_PRESETS[2])
}

/// The rate of frames actually sent, `fps / (frame_skip + 1)`, as a reduced fraction.
pub fn effective_fps(fps: u32, frame_skip: u32) -> (u32, u32) {
    fn gcd(a: u32, b: u32) -> u32 {
        if b == 0 {
            a
        } else {
            gcd(b, a % b)
        }
    }
    let (n, d) = (fps.max(1), frame_skip + 1);
    let g = gcd(n, d);
    (n / g, d / g)
}

/// ffmpeg's `-r` value, like Python's `str(Fraction)`: `"10"` or `"25/3"`.
pub fn fps_arg((num, den): (u32, u32)) -> String {
    if den == 1 {
        num.to_string()
    } else {
        format!("{num}/{den}")
    }
}

/// Python's float `//` (CPython `float_floor_div`), so the pacing matches it to the last bit.
fn py_floordiv(a: f64, b: f64) -> f64 {
    let m = a % b;
    let mut div = (a - m) / b;
    if m != 0.0 && ((b < 0.0) != (m < 0.0)) {
        div -= 1.0;
    }
    if div == 0.0 {
        return 0.0;
    }
    let mut floor = div.floor();
    if div - floor > 0.5 {
        floor += 1.0;
    }
    floor
}

/// How many video frames this render frame fills, so video time tracks wall time.
///
/// Returns `(count, next_due)`: 0 while ahead of schedule, more than 1 after a slow frame (the
/// encoder gets duplicates). A gap over `max_gap` seconds resyncs instead of filling it.
pub fn pace_capture_with_gap(now: f64, next_due: Option<f64>, interval: f64, max_gap: f64) -> (u32, f64) {
    match next_due {
        None => (1, now + interval),
        Some(due) if now - due > max_gap => (1, now + interval),
        Some(due) if now < due => (0, due),
        Some(due) => {
            let count = py_floordiv(now - due, interval) as u32 + 1;
            (count, due + count as f64 * interval)
        }
    }
}

/// [`pace_capture_with_gap`] with Python's 1 s gap.
pub fn pace_capture(now: f64, next_due: Option<f64>, interval: f64) -> (u32, f64) {
    pace_capture_with_gap(now, next_due, interval, 1.0)
}

/// Where the canvas sits in the framebuffer, offsets measured from the top-left.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Viewport {
    pub size: (i32, i32),
    pub offset: (i32, i32),
}

/// The capture rect clipped to the framebuffer, as `(x, y_from_bottom, width, height)` for
/// `glReadPixels`. The canvas can be larger than the window; only the part on screen exists.
pub fn visible_capture_rect(viewport: Option<Viewport>, framebuffer: (i32, i32)) -> (i32, i32, i32, i32) {
    let (fb_w, fb_h) = framebuffer;
    let Some(Viewport { size: (w, h), offset: (x, y) }) = viewport else { return (0, 0, fb_w, fb_h) };
    let (left, top) = (x.max(0), y.max(0));
    let width = (fb_w.min(x + w) - left).max(1);
    let height = (fb_h.min(y + h) - top).max(1);
    (left, fb_h - top - height, width, height)
}

fn even_up(n: u32) -> u32 {
    n + n % 2
}

fn scaled(n: u32, scale: f64) -> u32 {
    ((n as f64 * scale).round_ties_even() as u32).max(1)
}

/// Encoder frame size for a capture: scaled, each side rounded up to even (fixed per recording).
pub fn encoder_size(width: u32, height: u32, scale: f64) -> (u32, u32) {
    (even_up(scaled(width, scale)), even_up(scaled(height, scale)))
}

/// PNG frame size: scaled, or at scale 1 padded to even like Python's frames mode.
fn frames_size(width: u32, height: u32, scale: f64) -> (u32, u32) {
    if scale == 1.0 {
        (even_up(width), even_up(height))
    } else {
        (scaled(width, scale), scaled(height, scale))
    }
}

pub const GIF_FILTER: &str = "[0:v]split[a][b];[a]palettegen=stats_mode=single[p];[b][p]paletteuse=new=1";

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct RecordingSettings {
    pub output_dir: String,
    pub base_filename: String,
    /// `mp4`, `gif` or `png_sequence`.
    pub format: String,
    /// `ffmpeg` or `frames`.
    pub recording_mode: String,
    pub fps: u32,
    /// `low`, `medium`, `high` or `ultra`.
    pub quality: String,
    /// Seconds of recorded (not paused) time.
    pub max_duration: u32,
}

impl Default for RecordingSettings {
    fn default() -> Self {
        Self {
            output_dir: "demo_recordings".into(),
            base_filename: "recording".into(),
            format: "mp4".into(),
            recording_mode: "ffmpeg".into(),
            fps: 30,
            quality: "high".into(),
            max_duration: 60,
        }
    }
}

impl RecordingSettings {
    /// PNG frames instead of a video file.
    pub fn saves_frames(&self) -> bool {
        self.recording_mode == "frames" || self.format == "png_sequence"
    }

    /// Seconds between video frames.
    pub fn interval(&self) -> f64 {
        let (n, d) = effective_fps(self.fps, preset(&self.quality).frame_skip);
        d as f64 / n as f64
    }
}

/// ffmpeg arguments (without the program) for raw RGB frames of `width` x `height` on stdin.
///
/// Same order and values as Python, except the input is always `rgb24`: the host hands over RGB
/// (Python declared `rgba` for "ultra" because it read 4 components back).
pub fn ffmpeg_args(settings: &RecordingSettings, output: &Path, width: u32, height: u32) -> Vec<String> {
    let preset = preset(&settings.quality);
    let mut args: Vec<String> = vec![
        "-hide_banner".into(),
        "-nostats".into(),
        "-loglevel".into(),
        "error".into(),
        "-f".into(),
        "rawvideo".into(),
        "-vcodec".into(),
        "rawvideo".into(),
        "-s".into(),
        format!("{width}x{height}"),
        "-pix_fmt".into(),
        "rgb24".into(),
        "-r".into(),
        fps_arg(effective_fps(settings.fps, preset.frame_skip)),
        "-i".into(),
        "-".into(),
        "-an".into(),
        "-y".into(),
    ];
    let tail: Vec<String> = match settings.format.as_str() {
        "gif" => vec!["-filter_complex".into(), GIF_FILTER.into()],
        "mp4" => ["-c:v", "libx264", "-preset", "medium", "-crf", &preset.crf().to_string(), "-pix_fmt", "yuv420p"]
            .map(String::from)
            .to_vec(),
        _ => ["-c:v", "libx264", "-preset", "medium", "-crf", "23", "-pix_fmt", "yuv420p"].map(String::from).to_vec(),
    };
    args.extend(tail);
    args.push(output.to_string_lossy().into_owned());
    args
}

/// `<output_dir>/<base>_<stamp>.<format>`, or a folder of that name for PNG frames. A taken name
/// gets `_2`, `_3`... (Python overwrote a recording started in the same second).
pub fn output_path(settings: &RecordingSettings, stamp: &str, exists: impl Fn(&Path) -> bool) -> PathBuf {
    let dir = Path::new(&settings.output_dir);
    let ext = if settings.saves_frames() { String::new() } else { format!(".{}", settings.format) };
    let base = format!("{}_{stamp}", settings.base_filename);
    let mut n = 1;
    loop {
        let name = if n == 1 { format!("{base}{ext}") } else { format!("{base}_{n}{ext}") };
        let path = dir.join(name);
        if !exists(&path) {
            return path;
        }
        n += 1;
    }
}

/// `YYYYmmdd_HHMMSS` in local time (Python `time.strftime("%Y%m%d_%H%M%S")`), from the browser.
#[cfg(target_arch = "wasm32")]
pub fn timestamp_now() -> String {
    crate::web::media::local_timestamp()
}

/// `YYYYmmdd_HHMMSS` in local time (Python `time.strftime("%Y%m%d_%H%M%S")`); UTC where the
/// local zone is unknown.
#[cfg(not(target_arch = "wasm32"))]
pub fn timestamp_now() -> String {
    let secs =
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0);
    let (y, mo, d, h, mi, s) = local_time(secs).unwrap_or_else(|| utc_time(secs));
    format!("{y:04}{mo:02}{d:02}_{h:02}{mi:02}{s:02}")
}

type Civil = (i64, u32, u32, u32, u32, u32);

#[cfg(unix)]
fn local_time(secs: i64) -> Option<Civil> {
    use std::os::raw::{c_int, c_long};
    // The nine `int` fields every libc puts first, plus room for the platform's extra fields.
    #[repr(C)]
    struct Tm {
        sec: c_int,
        min: c_int,
        hour: c_int,
        mday: c_int,
        mon: c_int,
        year: c_int,
        wday: c_int,
        yday: c_int,
        isdst: c_int,
        _platform: [u64; 8],
    }
    extern "C" {
        fn localtime_r(time: *const c_long, out: *mut Tm) -> *mut Tm;
    }
    let t = c_long::try_from(secs).ok()?;
    let mut tm = std::mem::MaybeUninit::<Tm>::zeroed();
    // SAFETY: `localtime_r` is thread-safe and writes one `struct tm` into the buffer, which is
    // larger than the platform's `struct tm`; `time_t` is `long` on the Unix targets we build.
    let tm = unsafe {
        if localtime_r(&t, tm.as_mut_ptr()).is_null() {
            return None;
        }
        tm.assume_init()
    };
    let _ = (tm.wday, tm.yday, tm.isdst);
    Some((tm.year as i64 + 1900, (tm.mon + 1) as u32, tm.mday as u32, tm.hour as u32, tm.min as u32, tm.sec as u32))
}

#[cfg(not(unix))]
fn local_time(_secs: i64) -> Option<Civil> {
    None
}

/// Unix seconds to UTC civil time (Howard Hinnant's `civil_from_days`).
fn utc_time(secs: i64) -> Civil {
    let (days, rem) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let year = yoe + era * 400 + i64::from(month <= 2);
    (year, month, day, (rem / 3600) as u32, (rem % 3600 / 60) as u32, (rem % 60) as u32)
}

/// Frames queued for the writer at most (Python's queue size).
const MAX_QUEUE: usize = 300;
/// Memory the queue may hold; frames beyond it are dropped.
const MAX_QUEUE_BYTES: usize = 256 << 20;

/// One captured frame for the writer, written `copies` times.
struct FrameMsg {
    frame: Arc<CapturedFrame>,
    copies: u32,
    /// Number of the first copy (PNG file names).
    first: u64,
    target: (u32, u32),
    bytes: usize,
}

/// State shared between the service and its writer thread.
#[derive(Default)]
struct Shared {
    failed: AtomicBool,
    error: Mutex<Option<String>>,
    queued: AtomicUsize,
    queued_bytes: AtomicUsize,
    ffmpeg_active: AtomicBool,
}

impl Shared {
    fn fail(&self, message: String) {
        log::error!("recording: {message}");
        if let Ok(mut e) = self.error.lock() {
            e.get_or_insert(message);
        }
        self.failed.store(true, Ordering::SeqCst);
    }

    fn error(&self) -> Option<String> {
        self.error.lock().ok().and_then(|e| e.clone())
    }
}

struct Session {
    id: u64,
    /// Settings when the recording started (max_duration still follows changes).
    settings: RecordingSettings,
    output: PathBuf,
    interval: f64,
    /// Recorded seconds before the current run.
    active: f64,
    /// Kernel time the current run began; `None` while paused.
    running_since: Option<f64>,
    next_due: Option<f64>,
    frame_count: u64,
    dropped: u64,
    /// Encoder frame size, fixed by the first frame.
    target: Option<(u32, u32)>,
    tx: Option<mpsc::SyncSender<FrameMsg>>,
    shared: Arc<Shared>,
    /// Disconnects when the writer has finished.
    done: mpsc::Receiver<()>,
    /// The browser's recorder (web build), in place of `tx` and the writer thread.
    #[cfg(target_arch = "wasm32")]
    web: Option<crate::web::media::WebRecorder>,
}

impl Session {
    fn duration(&self, now: f64) -> f64 {
        self.active + self.running_since.map_or(0.0, |t| (now - t).max(0.0))
    }

    fn pause(&mut self, now: f64) {
        if let Some(t) = self.running_since.take() {
            self.active += (now - t).max(0.0);
        }
    }

    fn resume(&mut self, now: f64) {
        if self.running_since.is_none() {
            self.running_since = Some(now);
            // Resync: a short pause must not be filled with duplicates of the next frame.
            self.next_due = None;
        }
    }

    fn capturing(&self) -> bool {
        self.running_since.is_some() && self.writer_open() && !self.shared.failed.load(Ordering::Relaxed)
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn writer_open(&self) -> bool {
        self.tx.is_some()
    }

    #[cfg(target_arch = "wasm32")]
    fn writer_open(&self) -> bool {
        self.web.is_some()
    }
}

/// A stopped recording whose writer is still finalising the file.
struct Finishing {
    id: u64,
    output: PathBuf,
    frame_count: u64,
    duration: f64,
    error_reported: bool,
    done: mpsc::Receiver<()>,
    /// Web build: the stopped recorder, until the browser has delivered the file.
    #[cfg(target_arch = "wasm32")]
    web: Option<crate::web::media::WebRecorder>,
}

pub struct RecorderService {
    pub settings: RecordingSettings,
    session: Option<Session>,
    finishing: Vec<Finishing>,
    next_id: u64,
    last_error: Option<String>,
    last_output: Option<PathBuf>,
    /// Web build: size and type of the last downloaded recording.
    #[cfg(target_arch = "wasm32")]
    last_download: Option<(u64, String)>,
    /// Kernel time of the last tick, for typed reads.
    now: f64,
}

impl Default for RecorderService {
    fn default() -> Self {
        Self::new(RecordingSettings::default())
    }
}

impl RecorderService {
    pub fn new(settings: RecordingSettings) -> Self {
        Self {
            settings,
            session: None,
            finishing: Vec::new(),
            next_id: 1,
            last_error: None,
            last_output: None,
            #[cfg(target_arch = "wasm32")]
            last_download: None,
            now: 0.0,
        }
    }

    /// True when the host should read the canvas back and publish `display.frame` for kernel
    /// time `now` (recording, not paused, and a video frame is due).
    pub fn capture_due(&self, now: f64) -> bool {
        self.session.as_ref().is_some_and(|s| s.capturing() && pace_capture(now, s.next_due, s.interval).0 > 0)
    }

    pub fn is_recording(&self) -> bool {
        self.session.is_some()
    }

    pub fn is_paused(&self) -> bool {
        self.session.as_ref().is_some_and(|s| s.running_since.is_none())
    }

    /// The `recording_status` reply at the last tick's time.
    pub fn info(&self) -> Value {
        self.info_at(self.now)
    }

    fn info_at(&self, now: f64) -> Value {
        let Some(s) = &self.session else {
            let mut v = json!({"status": "stopped"});
            if let Some(e) = &self.last_error {
                v["error"] = json!(e);
            }
            if !self.finishing.is_empty() {
                v["saving"] = json!(true);
            }
            if let Some(out) = &self.last_output {
                v["last_output"] = json!(out.to_string_lossy());
            }
            #[cfg(target_arch = "wasm32")]
            if let Some((size, mime)) = &self.last_download {
                v["last_size"] = json!(size);
                v["last_mime"] = json!(mime);
            }
            return v;
        };
        let duration = s.duration(now);
        #[allow(unused_mut)]
        let mut info = json!({
            "status": if s.running_since.is_some() { "recording" } else { "paused" },
            "duration": duration,
            "remaining": (s.settings.max_duration as f64 - duration).max(0.0),
            "frame_count": s.frame_count,
            "dropped": s.dropped,
            "fps": s.settings.fps,
            "quality": s.settings.quality,
            "format": s.settings.format,
            "recording_mode": s.settings.recording_mode,
            "output_path": s.output.to_string_lossy(),
            "queue_size": s.shared.queued.load(Ordering::Relaxed),
            "ffmpeg_active": s.shared.ffmpeg_active.load(Ordering::Relaxed),
            "error": s.shared.error(),
        });
        #[cfg(target_arch = "wasm32")]
        if let Some(w) = &s.web {
            info["mime"] = json!(w.mime());
            info["bytes"] = json!(w.bytes());
        }
        info
    }

    /// Settings with the choices the UI offers (`recording_settings` reply).
    pub fn settings_info(&self) -> Value {
        json!({"settings": self.settings, "quality_presets": QUALITY_PRESETS, "formats": FORMATS, "modes": MODES})
    }

    fn notice(cx: &mut Context<'_>, level: &str, text: impl Into<String>) {
        cx.publish("notice", json!({"level": level, "text": text.into()}));
    }

    fn changed(&self, cx: &mut Context<'_>) {
        let info = self.info_at(cx.now());
        cx.publish("recording.changed", info);
    }

    /// Web: a `MediaRecorder` session (see the module docs). It starts recording with the first
    /// frame, whose size fixes the output size.
    #[cfg(target_arch = "wasm32")]
    fn start(&mut self, cx: &mut Context<'_>) -> Result<(), String> {
        if self.session.is_some() {
            return Err("a recording is already in progress".into());
        }
        let settings = self.settings.clone();
        if settings.saves_frames() {
            return Err("PNG frames need the desktop app; in the browser choose the mp4 format".into());
        }
        if settings.format != "mp4" {
            return Err(format!(
                "{} recording needs the desktop app; in the browser choose the mp4 format (saved as MP4 or WebM)",
                settings.format.to_uppercase()
            ));
        }
        let preset = preset(&settings.quality);
        let (n, d) = effective_fps(settings.fps, preset.frame_skip);
        let stem = format!("{}_{}", settings.base_filename, timestamp_now());
        let web = crate::web::media::WebRecorder::new(&stem, n as f64 / d as f64, web_bits_per_pixel(preset))?;
        let output = PathBuf::from(web.file_name());
        log::info!("recording {} ({} {} @ {} fps)", output.display(), web.mime(), settings.quality, settings.fps);
        Self::notice(cx, "info", format!("Recording {}", output.display()));
        let id = self.next_id;
        self.next_id += 1;
        let (_done_tx, done) = mpsc::channel::<()>();
        let now = cx.now();
        self.session = Some(Session {
            id,
            interval: settings.interval(),
            settings,
            output,
            active: 0.0,
            running_since: Some(now),
            next_due: None,
            frame_count: 0,
            dropped: 0,
            target: None,
            tx: None,
            shared: Arc::new(Shared::default()),
            done,
            web: Some(web),
        });
        self.last_error = None;
        cx.wake();
        Ok(())
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn start(&mut self, cx: &mut Context<'_>) -> Result<(), String> {
        if self.session.is_some() {
            return Err("a recording is already in progress".into());
        }
        let mut settings = self.settings.clone();
        let ffmpeg = if settings.saves_frames() { None } else { super::video::find_program("ffmpeg") };
        if !settings.saves_frames() && ffmpeg.is_none() {
            // For this recording only (Python switched the setting for good).
            settings.recording_mode = "frames".into();
            log::warn!("ffmpeg not found; recording PNG frames instead");
            Self::notice(cx, "warning", "FFmpeg was not found: saving PNG frames instead");
        }
        std::fs::create_dir_all(&settings.output_dir)
            .map_err(|e| format!("cannot create {}: {e}", settings.output_dir))?;
        let output = output_path(&settings, &timestamp_now(), |p| p.exists());
        if settings.saves_frames() {
            std::fs::create_dir(&output).map_err(|e| format!("cannot create {}: {e}", output.display()))?;
        }
        let (tx, rx) = mpsc::sync_channel(MAX_QUEUE);
        let (done_tx, done) = mpsc::channel::<()>();
        let shared = Arc::new(Shared::default());
        let id = self.next_id;
        self.next_id += 1;
        let job = native::WriterJob { settings: settings.clone(), output: output.clone(), ffmpeg };
        let writer_shared = shared.clone();
        cx.spawn("recorder.finished", move || {
            let _done = done_tx; // dropped when the writer is finished
            let mut result = native::run_writer(job, rx, writer_shared);
            result["id"] = json!(id);
            Ok((result, None))
        });
        log::info!(
            "recording to {} ({} {} @ {} fps)",
            output.display(),
            settings.format,
            settings.quality,
            settings.fps
        );
        Self::notice(cx, "info", format!("Recording to {}", output.display()));
        let now = cx.now();
        self.session = Some(Session {
            id,
            interval: settings.interval(),
            settings,
            output,
            active: 0.0,
            running_since: Some(now),
            next_due: None,
            frame_count: 0,
            dropped: 0,
            target: None,
            tx: Some(tx),
            shared,
            done,
            #[cfg(target_arch = "wasm32")]
            web: None,
        });
        self.last_error = None;
        cx.wake();
        Ok(())
    }

    /// Ends the recording; the writer finalises the file in the background.
    fn stop(&mut self, cx: &mut Context<'_>, reason: &str, error_reported: bool) -> Result<(), String> {
        let mut s = self.session.take().ok_or("no recording in progress")?;
        let now = cx.now();
        s.pause(now);
        drop(s.tx.take()); // the writer drains the queue, then closes the encoder
        #[cfg(target_arch = "wasm32")]
        if let Some(w) = s.web.as_mut() {
            w.stop(); // the browser delivers the file asynchronously (polled in `tick`)
        }
        log::info!("recording stopped ({reason}): {:.1} s, {} frames", s.active, s.frame_count);
        self.finishing.push(Finishing {
            id: s.id,
            output: s.output,
            frame_count: s.frame_count,
            duration: s.active,
            error_reported,
            done: s.done,
            #[cfg(target_arch = "wasm32")]
            web: s.web,
        });
        Ok(())
    }

    /// Web: stops any recording (the page is going away; the browser may still deliver it).
    #[cfg(target_arch = "wasm32")]
    pub fn shutdown(&mut self) {
        if let Some(mut s) = self.session.take() {
            if let Some(w) = s.web.as_mut() {
                w.stop();
            }
        }
    }

    /// Stops any recording and waits for every writer to finish (called on drop).
    #[cfg(not(target_arch = "wasm32"))]
    pub fn shutdown(&mut self) {
        if let Some(mut s) = self.session.take() {
            log::info!("finalising the recording in progress before exit: {}", s.output.display());
            drop(s.tx.take());
            s.pause(self.now);
            self.finishing.push(Finishing {
                id: s.id,
                output: s.output,
                frame_count: s.frame_count,
                duration: s.active,
                error_reported: false,
                done: s.done,
            });
        }
        for f in self.finishing.drain(..) {
            if let Ok(()) | Err(mpsc::RecvTimeoutError::Timeout) =
                f.done.recv_timeout(std::time::Duration::from_secs(90))
            {
                log::error!("recording writer for {} did not finish in time", f.output.display());
            }
        }
    }

    fn finished(&mut self, cx: &mut Context<'_>, event: &Event) {
        let id = event.data["id"].as_u64();
        let Some(pos) = self.finishing.iter().position(|f| Some(f.id) == id || id.is_none()) else { return };
        let f = self.finishing.remove(pos);
        let error = match &event.error {
            Some(e) => Some(e.message.clone()),
            None => event.data["error"].as_str().map(str::to_owned),
        };
        match error {
            Some(e) => {
                if !f.error_reported {
                    Self::notice(cx, "error", format!("Recording failed: {e}"));
                }
                self.last_error = Some(e);
            }
            None if event.data["written"].as_u64() == Some(0) => {
                let _ = std::fs::remove_dir(&f.output); // an empty PNG folder; no-op for a file
                Self::notice(cx, "warning", "The recording captured no frames; nothing was saved");
            }
            None => {
                let written = event.data["written"].as_u64().unwrap_or(f.frame_count);
                log::info!("recording saved: {} ({written} frames, {:.1} s)", f.output.display(), f.duration);
                let verb = if cfg!(target_arch = "wasm32") { "Downloaded" } else { "Saved" };
                Self::notice(
                    cx,
                    "info",
                    format!("{verb} recording: {} ({written} frames, {:.1} s)", f.output.display(), f.duration),
                );
                #[cfg(target_arch = "wasm32")]
                if let (Some(size), Some(mime)) = (event.data["size"].as_u64(), event.data["mime"].as_str()) {
                    self.last_download = Some((size, mime.to_owned()));
                }
                self.last_output = Some(f.output);
            }
        }
        self.changed(cx);
    }

    fn on_frame(&mut self, cx: &mut Context<'_>, event: &Event) {
        let Some(frame) = event.get::<CapturedFrame>() else { return };
        let now = event.data["time"].as_f64().unwrap_or_else(|| cx.now());
        let Some(s) = self.session.as_mut() else { return };
        if !s.capturing() {
            return;
        }
        let (w, h) = (frame.width, frame.height);
        let bytes = w as usize * h as usize * 3;
        if w == 0 || h == 0 || frame.rgb.len() != bytes {
            log::warn!("recording: ignoring a malformed {w}x{h} frame ({} bytes)", frame.rgb.len());
            return;
        }
        let (copies, next) = pace_capture(now, s.next_due, s.interval);
        s.next_due = Some(next);
        if copies == 0 {
            return;
        }
        let scale = preset(&s.settings.quality).scale_factor;
        let target = if s.settings.saves_frames() {
            frames_size(w, h, scale)
        } else {
            *s.target.get_or_insert_with(|| encoder_size(w, h, scale))
        };
        #[cfg(target_arch = "wasm32")]
        if let Some(w) = s.web.as_mut() {
            // The browser records in real time: one canvas update per due frame.
            match w.push(frame.width, frame.height, &frame.rgb, target) {
                Ok(()) => s.frame_count += copies as u64,
                Err(e) => s.shared.fail(e),
            }
            return;
        }
        let Some(tx) = &s.tx else { return };
        let shared = &s.shared;
        if shared.queued_bytes.load(Ordering::SeqCst) + bytes > MAX_QUEUE_BYTES {
            log::debug!("recording queue full, dropping a frame");
            s.dropped += copies as u64;
            return;
        }
        shared.queued.fetch_add(1, Ordering::SeqCst);
        shared.queued_bytes.fetch_add(bytes, Ordering::SeqCst);
        match tx.try_send(FrameMsg { frame, copies, first: s.frame_count, target, bytes }) {
            Ok(()) => s.frame_count += copies as u64,
            Err(_) => {
                shared.queued.fetch_sub(1, Ordering::SeqCst);
                shared.queued_bytes.fetch_sub(bytes, Ordering::SeqCst);
                log::debug!("recording queue full, dropping a frame");
                s.dropped += copies as u64;
            }
        }
    }

    fn control(&mut self, cx: &mut Context<'_>, action: &str) -> Result<(), String> {
        let now = cx.now();
        match action {
            "start" => self.start(cx)?,
            "stop" => self.stop(cx, "stop", false)?,
            "toggle" if self.session.is_some() => self.stop(cx, "stop", false)?,
            "toggle" => self.start(cx)?,
            "pause" | "resume" | "toggle_pause" => {
                let s = self.session.as_mut().ok_or("no recording in progress")?;
                let pause = match action {
                    "pause" => true,
                    "resume" => false,
                    _ => s.running_since.is_some(),
                };
                if pause {
                    s.pause(now);
                } else {
                    s.resume(now);
                    cx.wake();
                }
                #[cfg(target_arch = "wasm32")]
                if let Some(w) = s.web.as_mut() {
                    w.set_paused(pause);
                }
            }
            "open_folder" => self.open_folder(cx)?,
            other => return Err(format!("unknown action '{other}'")),
        }
        if action != "open_folder" {
            self.changed(cx);
        }
        Ok(())
    }

    #[cfg(target_arch = "wasm32")]
    fn open_folder(&mut self, _cx: &mut Context<'_>) -> Result<(), String> {
        Err("not available in the web build".into())
    }

    /// Opens the output folder in the platform's file manager (Python ran `explorer`, which
    /// only works on Windows).
    #[cfg(not(target_arch = "wasm32"))]
    fn open_folder(&mut self, cx: &mut Context<'_>) -> Result<(), String> {
        let dir = PathBuf::from(&self.settings.output_dir);
        std::fs::create_dir_all(&dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
        let program = if cfg!(target_os = "macos") {
            "open"
        } else if cfg!(windows) {
            "explorer"
        } else {
            "xdg-open"
        };
        cx.spawn("recorder.opened_folder", move || {
            std::process::Command::new(program)
                .arg(&dir)
                .status()
                .map(|_| (Value::Null, None))
                .map_err(|e| Error::failed(format!("{program} failed: {e}")))
        });
        Ok(())
    }

    fn apply_settings(&mut self, p: &Value) {
        let s = &mut self.settings;
        if let Some(fps) = p["fps"].as_u64() {
            s.fps = fps as u32;
        }
        if let Some(v) = p["format"].as_str() {
            s.format = v.to_owned();
        }
        if let Some(v) = p["quality"].as_str() {
            s.quality = v.to_owned();
        }
        if let Some(v) = p["recording_mode"].as_str() {
            s.recording_mode = v.to_owned();
        }
        if let Some(v) = p["output_dir"].as_str().filter(|v| !v.trim().is_empty()) {
            s.output_dir = v.to_owned();
        }
        if let Some(v) = p["max_duration"].as_u64() {
            s.max_duration = v as u32;
            if let Some(session) = self.session.as_mut() {
                session.settings.max_duration = v as u32;
            }
        }
    }
}

/// Web recordings: bits per pixel per frame for the `MediaRecorder` bitrate, from the quality
/// preset (the x264 CRF has no browser counterpart). About 2.7 Mbit/s for 768x576 at 30 fps on
/// "high".
pub fn web_bits_per_pixel(preset: &QualityPreset) -> f64 {
    match preset.key {
        "low" => 0.05,
        "medium" => 0.1,
        "ultra" => 0.4,
        _ => 0.2,
    }
}

#[cfg(target_arch = "wasm32")]
impl RecorderService {
    /// Reports a recorder error to the session (which then stops, as with a dead ffmpeg) and
    /// finishes stopped recordings whose file the browser has delivered.
    fn poll_web(&mut self, cx: &mut Context<'_>) {
        if let Some(s) = &self.session {
            if let Some(e) = s.web.as_ref().and_then(|w| w.error()) {
                s.shared.fail(e);
            }
        }
        let done: Vec<(u64, Result<Option<crate::web::media::Saved>, String>)> =
            self.finishing.iter().filter_map(|f| Some((f.id, f.web.as_ref()?.result()?))).collect();
        for (id, result) in done {
            let data = match result {
                Ok(Some(saved)) => {
                    let written = self.finishing.iter().find(|f| f.id == id).map_or(0, |f| f.frame_count);
                    json!({"id": id, "written": written, "error": Value::Null, "output": saved.name,
                           "size": saved.size, "mime": saved.mime})
                }
                Ok(None) => {
                    // After a failure that was already reported, "no frames" would only confuse.
                    let reported = self.finishing.iter().any(|f| f.id == id && f.error_reported);
                    let error = self.last_error.clone().filter(|_| reported);
                    json!({"id": id, "written": 0, "error": error})
                }
                Err(e) => json!({"id": id, "written": 0, "error": e}),
            };
            self.finished(cx, &Event::new("recorder.finished", data));
        }
    }
}

impl Drop for RecorderService {
    fn drop(&mut self) {
        self.shutdown();
    }
}

impl Service for RecorderService {
    fn name(&self) -> &'static str {
        "recorder"
    }

    fn commands(&self) -> Vec<CommandSpec> {
        let quality: Vec<&str> = QUALITY_PRESETS.iter().map(|p| p.key).collect();
        vec![
            CommandSpec::new(
                "recording",
                "Start, stop, pause, resume or toggle recording the canvas to the output folder (toggle_pause flips \
                 pause; open_folder shows the output folder). Replies with recording_status.",
            )
            .arg(
                "action",
                json!({"type": "string", "enum": ["start", "stop", "pause", "resume", "toggle", "toggle_pause", "open_folder"]}),
            ),
            CommandSpec::new(
                "recording_status",
                "Recording state: status (stopped/recording/paused), duration, remaining, frame_count, fps, quality, \
                 format, recording_mode, output_path, queue_size, ffmpeg_active, error. In the browser also mime and \
                 bytes while recording, and last_size and last_mime of the last download.",
            )
            .read_only(),
            CommandSpec::new(
                "recording_settings",
                "Change recording settings (used by the next recording; max_duration applies at once). Replies with \
                 the settings and the available presets, formats and modes.",
            )
            .param("fps", json!({"type": "integer", "minimum": 1, "maximum": 120}))
            .param("format", json!({"type": "string", "enum": FORMATS}))
            .param("quality", json!({"type": "string", "enum": quality}))
            .param("recording_mode", json!({"type": "string", "enum": MODES}))
            .param("max_duration", json!({"type": "integer", "minimum": 1, "maximum": 3600}))
            .param("output_dir", json!({"type": "string"})),
        ]
    }

    fn handle(&mut self, cx: &mut Context<'_>, method: &str, p: Value) -> Result<Value, Error> {
        match method {
            "recording" => {
                let action = p["action"].as_str().unwrap_or_default();
                match self.control(cx, action) {
                    Ok(()) => Ok(self.info_at(cx.now())),
                    Err(e) => {
                        Err(Error::failed(format!("Recording {action} failed: {e}")).with_data(self.info_at(cx.now())))
                    }
                }
            }
            "recording_status" => Ok(self.info_at(cx.now())),
            "recording_settings" => {
                self.apply_settings(&p);
                Ok(self.settings_info())
            }
            _ => Err(Error::not_found(method.to_owned())),
        }
    }

    fn subscriptions(&self) -> Vec<&'static str> {
        vec!["display.frame"]
    }

    fn on_event(&mut self, cx: &mut Context<'_>, event: &Event) {
        match event.topic.as_str() {
            "display.frame" => self.on_frame(cx, event),
            "recorder.finished" => self.finished(cx, event),
            "recorder.opened_folder" => {
                if let Some(e) = &event.error {
                    Self::notice(cx, "warning", format!("Could not open the recordings folder: {}", e.message));
                }
            }
            _ => {}
        }
    }

    fn tick(&mut self, cx: &mut Context<'_>) {
        let now = cx.now();
        self.now = now;
        #[cfg(target_arch = "wasm32")]
        self.poll_web(cx);
        let Some(s) = &self.session else { return };
        if s.shared.failed.load(Ordering::SeqCst) {
            // Stop at once instead of recording into a dead encoder until the user notices.
            let error = s.shared.error().unwrap_or_else(|| "the encoder failed".into());
            Self::notice(cx, "error", format!("Recording failed: {error}"));
            self.last_error = Some(error);
            let _ = self.stop(cx, "encoder failed", true);
            self.changed(cx);
            return;
        }
        if s.duration(now) > s.settings.max_duration as f64 {
            Self::notice(cx, "info", format!("Maximum recording duration reached ({} s)", s.settings.max_duration));
            let _ = self.stop(cx, "max duration", false);
            self.changed(cx);
            return;
        }
        if s.running_since.is_some() {
            cx.wake(); // the host must keep rendering frames to record
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
mod native {
    use std::borrow::Cow;
    use std::collections::VecDeque;
    use std::io::{BufRead, BufReader, Write};
    use std::path::{Path, PathBuf};
    use std::process::{Child, ChildStdin, ExitStatus, Stdio};
    use std::sync::atomic::Ordering;
    use std::sync::{mpsc, Arc, Mutex};
    use std::thread::JoinHandle;
    use std::time::{Duration, Instant};

    use dither_kernel::{json, Value};
    use image::codecs::png::{CompressionType, FilterType as PngFilter, PngEncoder};
    use image::imageops::{resize, FilterType};
    use image::{ExtendedColorType, ImageBuffer, ImageEncoder, Rgb};

    use super::{ffmpeg_args, preset, CapturedFrame, FrameMsg, RecordingSettings, Shared};

    /// How long ffmpeg may take to finish the file after the last frame.
    const FINISH_TIMEOUT: Duration = Duration::from_secs(60);
    const STDERR_LINES: usize = 50;

    pub struct WriterJob {
        pub settings: RecordingSettings,
        pub output: PathBuf,
        /// `None` for PNG frames.
        pub ffmpeg: Option<PathBuf>,
    }

    /// Fits a frame to the output size: as is, padded by edge pixels when one pixel short
    /// (odd sizes), else Lanczos-resized (which also absorbs canvas changes mid-recording).
    pub fn fit(frame: &CapturedFrame, tw: u32, th: u32) -> Cow<'_, [u8]> {
        let (w, h) = (frame.width, frame.height);
        if (w, h) == (tw, th) {
            return Cow::Borrowed(&frame.rgb);
        }
        if tw >= w && th >= h && tw - w <= 1 && th - h <= 1 {
            let (w, tw) = (w as usize, tw as usize);
            let mut out = Vec::with_capacity(tw * th as usize * 3);
            for y in 0..th.min(h) as usize {
                let row = &frame.rgb[y * w * 3..(y + 1) * w * 3];
                out.extend_from_slice(row);
                for _ in w..tw {
                    out.extend_from_slice(&row[row.len() - 3..]);
                }
            }
            if th > h {
                let last = out[out.len() - tw * 3..].to_vec();
                out.extend_from_slice(&last);
            }
            return Cow::Owned(out);
        }
        let src = ImageBuffer::<Rgb<u8>, &[u8]>::from_raw(w, h, &frame.rgb[..]).expect("frame size checked on arrival");
        Cow::Owned(resize(&src, tw, th, FilterType::Lanczos3).into_raw())
    }

    fn wait_timeout(child: &mut Child, timeout: Duration) -> Option<ExitStatus> {
        let start = Instant::now();
        loop {
            match child.try_wait() {
                Ok(Some(status)) => return Some(status),
                Ok(None) if start.elapsed() < timeout => std::thread::sleep(Duration::from_millis(10)),
                _ => return None,
            }
        }
    }

    /// A running ffmpeg reading raw frames on stdin.
    struct Encoder {
        child: Child,
        stdin: Option<ChildStdin>,
        tail: Arc<Mutex<VecDeque<String>>>,
        drain: Option<JoinHandle<()>>,
    }

    impl Encoder {
        fn spawn(program: &Path, args: &[String]) -> Result<Self, String> {
            log::info!("starting {} {}", program.display(), args.join(" "));
            let mut child = crate::services::video::tool_command(program)
                .args(args)
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .stderr(Stdio::piped())
                .spawn()
                .map_err(|e| format!("FFmpeg failed to start: {e}"))?;
            let stdin = child.stdin.take();
            let stderr = child.stderr.take().ok_or("ffmpeg has no stderr")?;
            let tail = Arc::new(Mutex::new(VecDeque::new()));
            let lines = tail.clone();
            // Drained so ffmpeg never blocks on a full stderr pipe.
            let drain = std::thread::Builder::new()
                .name("ffmpeg-stderr".into())
                .spawn(move || {
                    for line in BufReader::new(stderr).lines().map_while(Result::ok) {
                        if let Ok(mut t) = lines.lock() {
                            if t.len() == STDERR_LINES {
                                t.pop_front();
                            }
                            t.push_back(line);
                        }
                    }
                })
                .ok();
            Ok(Self { child, stdin, tail, drain })
        }

        fn write(&mut self, data: &[u8], copies: u32) -> std::io::Result<()> {
            let stdin = self.stdin.as_mut().ok_or(std::io::ErrorKind::BrokenPipe)?;
            for _ in 0..copies {
                stdin.write_all(data)?;
            }
            stdin.flush()
        }

        fn tail(&self) -> String {
            self.tail.lock().map(|t| t.iter().cloned().collect::<Vec<_>>().join("\n")).unwrap_or_default()
        }

        /// Closes stdin and waits for ffmpeg to finish the file.
        fn finish(mut self, timeout: Duration) -> Result<(), String> {
            drop(self.stdin.take());
            let status = wait_timeout(&mut self.child, timeout);
            if status.is_none() {
                let _ = self.child.kill();
                let _ = self.child.wait();
            }
            if let Some(d) = self.drain.take() {
                let _ = d.join();
            }
            match status {
                None => Err(format!("FFmpeg did not finish within {} s and was stopped", timeout.as_secs())),
                Some(s) if s.success() => Ok(()),
                Some(s) => Err(format!("FFmpeg exited with {s}: {}", self.tail())),
            }
        }
    }

    fn save_pngs(
        dir: &Path,
        pixels: &[u8],
        (w, h): (u32, u32),
        first: u64,
        copies: u32,
        optimize: bool,
    ) -> Result<(), String> {
        // Python saved with `optimize = quality < 90`; Default keeps up with the frame rate
        // better than Best, Fast is the unoptimised "ultra".
        let compression = if optimize { CompressionType::Default } else { CompressionType::Fast };
        let mut png = Vec::new();
        PngEncoder::new_with_quality(&mut png, compression, PngFilter::Adaptive)
            .write_image(pixels, w, h, ExtendedColorType::Rgb8)
            .map_err(|e| format!("cannot encode PNG: {e}"))?;
        for i in 0..copies as u64 {
            let path = dir.join(format!("frame_{:06}.png", first + i));
            std::fs::write(&path, &png).map_err(|e| format!("cannot save {}: {e}", path.display()))?;
        }
        Ok(())
    }

    /// The writer thread: feeds frames to ffmpeg (or saves PNGs) until the queue closes, then
    /// finalises the output. Returns `{written, error, output}`.
    pub fn run_writer(job: WriterJob, rx: mpsc::Receiver<FrameMsg>, shared: Arc<Shared>) -> Value {
        let frames = job.settings.saves_frames();
        let optimize = preset(&job.settings.quality).compression_quality < 90;
        let mut encoder: Option<Encoder> = None;
        let mut written: u64 = 0;
        for msg in rx.iter() {
            shared.queued.fetch_sub(1, Ordering::SeqCst);
            shared.queued_bytes.fetch_sub(msg.bytes, Ordering::SeqCst);
            if shared.failed.load(Ordering::SeqCst) {
                continue; // drop the rest; the service stops the recording
            }
            let pixels = fit(&msg.frame, msg.target.0, msg.target.1);
            let result = if frames {
                save_pngs(&job.output, &pixels, msg.target, msg.first, msg.copies, optimize)
            } else {
                if encoder.is_none() {
                    let program = job.ffmpeg.as_deref().unwrap_or(Path::new("ffmpeg"));
                    let args = ffmpeg_args(&job.settings, &job.output, msg.target.0, msg.target.1);
                    match Encoder::spawn(program, &args) {
                        Ok(e) => {
                            shared.ffmpeg_active.store(true, Ordering::SeqCst);
                            encoder = Some(e);
                        }
                        Err(e) => {
                            shared.fail(e);
                            continue;
                        }
                    }
                }
                let enc = encoder.as_mut().expect("encoder started above");
                match enc.write(&pixels, msg.copies) {
                    Ok(()) => Ok(()),
                    Err(_) => {
                        // ffmpeg is gone; collect its last words before reporting.
                        let enc = encoder.take().expect("encoder present");
                        let tail = enc.tail();
                        let finish = enc.finish(Duration::from_secs(2));
                        shared.ffmpeg_active.store(false, Ordering::SeqCst);
                        let detail = match finish {
                            Err(e) if tail.is_empty() => e,
                            _ => tail,
                        };
                        Err(format!("FFmpeg process ended unexpectedly: {detail}"))
                    }
                }
            };
            match result {
                Ok(()) => written += msg.copies as u64,
                Err(e) => shared.fail(e),
            }
        }
        if let Some(enc) = encoder.take() {
            if let Err(e) = enc.finish(FINISH_TIMEOUT) {
                shared.fail(e);
            }
        }
        shared.ffmpeg_active.store(false, Ordering::SeqCst);
        if written == 0 && shared.error().is_none() {
            log::warn!("recording {} has no frames", job.output.display());
        }
        json!({"written": written, "error": shared.error(), "output": job.output.to_string_lossy()})
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frames_for(render_times: &[f64], interval: f64) -> u32 {
        let mut due = None;
        let mut total = 0;
        for &t in render_times {
            let (n, next) = pace_capture(t, due, interval);
            due = Some(next);
            total += n;
        }
        total
    }

    #[test]
    fn fast_render_loop_is_thinned_to_the_video_rate() {
        // 120 fps for one second recorded at 30 fps: one second of video.
        let times: Vec<f64> = (0..120).map(|i| i as f64 / 120.0).collect();
        assert_eq!(frames_for(&times, 1.0 / 30.0), 30);
    }

    #[test]
    fn slow_frames_are_filled_with_duplicates() {
        // 10 fps for one second recorded at 30 fps: the last frame's 2 copies are not due yet.
        let times: Vec<f64> = (0..10).map(|i| i as f64 / 10.0).collect();
        assert_eq!(frames_for(&times, 1.0 / 30.0), 28);
    }

    #[test]
    fn pause_resyncs_instead_of_filling() {
        let (_, due) = pace_capture(0.0, None, 0.1);
        let (n, due) = pace_capture(5.0, Some(due), 0.1);
        assert_eq!(n, 1);
        assert!((due - 5.1).abs() < 1e-9);
        assert_eq!(pace_capture(5.05, Some(due), 0.1).0, 0);
    }

    #[test]
    fn capture_rect_is_clipped_to_the_window() {
        // Portrait 192x256 canvas at 4x (768x1024) centred in a 1024x768 window.
        let vp = Viewport { size: (768, 1024), offset: (128, 0) };
        assert_eq!(visible_capture_rect(Some(vp), (1024, 768)), (128, 0, 768, 768));
        // A canvas that fits is captured whole; y is converted to bottom-left origin.
        let vp = Viewport { size: (640, 480), offset: (192, 144) };
        assert_eq!(visible_capture_rect(Some(vp), (1024, 768)), (192, 144, 640, 480));
        assert_eq!(visible_capture_rect(None, (800, 600)), (0, 0, 800, 600));
    }

    #[test]
    fn effective_fps_matches_kept_frames() {
        assert_eq!(effective_fps(30, 0), (30, 1));
        assert_eq!(effective_fps(30, 1), (15, 1));
        assert_eq!(effective_fps(30, 2), (10, 1));
        assert_eq!(effective_fps(25, 2), (25, 3));
        assert_eq!(fps_arg(effective_fps(25, 2)), "25/3");
        assert_eq!(fps_arg(effective_fps(30, 2)), "10");
    }

    #[test]
    fn crf_matches_the_python_table() {
        let crfs: Vec<i32> = QUALITY_PRESETS.iter().map(QualityPreset::crf).collect();
        assert_eq!(crfs, vec![20, 12, 7, 2]);
    }

    fn opt<'a>(args: &'a [String], flag: &str) -> &'a str {
        let i = args.iter().position(|a| a == flag).unwrap_or_else(|| panic!("{flag} missing"));
        &args[i + 1]
    }

    #[test]
    fn mp4_args() {
        let s = RecordingSettings::default();
        let args = ffmpeg_args(&s, Path::new("out.mp4"), 640, 480);
        assert_eq!(opt(&args, "-s"), "640x480");
        assert_eq!(opt(&args, "-pix_fmt"), "rgb24");
        assert_eq!(opt(&args, "-r"), "30");
        assert_eq!(opt(&args, "-c:v"), "libx264");
        assert_eq!(opt(&args, "-crf"), "7");
        assert_eq!(opt(&args, "-loglevel"), "error");
        assert_eq!(args.last().unwrap(), "out.mp4");
        let expected = "-hide_banner -nostats -loglevel error -f rawvideo -vcodec rawvideo -s 640x480 -pix_fmt rgb24 \
                        -r 30 -i - -an -y -c:v libx264 -preset medium -crf 7 -pix_fmt yuv420p out.mp4";
        assert_eq!(args.join(" "), expected);
    }

    #[test]
    fn low_quality_uses_effective_fps_and_ultra_declares_rgb_input() {
        let low = RecordingSettings { quality: "low".into(), ..Default::default() };
        assert_eq!(opt(&ffmpeg_args(&low, Path::new("o.mp4"), 640, 480), "-r"), "10");
        assert!((low.interval() - 0.1).abs() < 1e-12);
        let ultra = RecordingSettings { quality: "ultra".into(), ..Default::default() };
        let args = ffmpeg_args(&ultra, Path::new("o.mp4"), 640, 480);
        // The first -pix_fmt is the rawvideo input; it must match the RGB bytes the host sends.
        assert!(args.iter().position(|a| a == "-pix_fmt") < args.iter().position(|a| a == "-i"));
        assert_eq!(opt(&args, "-pix_fmt"), "rgb24");
        assert_eq!(opt(&args, "-crf"), "2");
    }

    #[test]
    fn gif_args_use_a_single_filtergraph() {
        let s = RecordingSettings { format: "gif".into(), ..Default::default() };
        let args = ffmpeg_args(&s, Path::new("out.gif"), 320, 240);
        let graph = opt(&args, "-filter_complex");
        assert!(graph.contains("palettegen") && graph.contains("paletteuse"));
        assert_eq!(args.last().unwrap(), "out.gif");
        assert!(!args.iter().any(|a| a.ends_with(".png") || a == "-c:v"));
    }

    #[test]
    fn output_names_follow_python_and_never_collide() {
        let s = RecordingSettings::default();
        let taken =
            |p: &Path| p.ends_with("recording_20261102_153000.mp4") || p.ends_with("recording_20261102_153000_2.mp4");
        assert_eq!(
            output_path(&s, "20261102_153000", |_| false),
            Path::new("demo_recordings/recording_20261102_153000.mp4")
        );
        assert_eq!(
            output_path(&s, "20261102_153000", taken),
            Path::new("demo_recordings/recording_20261102_153000_3.mp4")
        );
        let frames = RecordingSettings { format: "png_sequence".into(), ..Default::default() };
        assert_eq!(output_path(&frames, "x", |_| false), Path::new("demo_recordings/recording_x"));
        let mode = RecordingSettings { recording_mode: "frames".into(), ..Default::default() };
        assert!(mode.saves_frames());
    }

    #[test]
    fn timestamps_have_python_shape() {
        assert_eq!(utc_time(0), (1970, 1, 1, 0, 0, 0));
        assert_eq!(utc_time(1_793_633_400), (2026, 11, 2, 15, 30, 0));
        assert_eq!(utc_time(951_782_400), (2000, 2, 29, 0, 0, 0));
        let stamp = timestamp_now();
        assert_eq!(stamp.len(), 15);
        assert_eq!(stamp.as_bytes()[8], b'_');
        assert!(stamp.chars().filter(|c| *c != '_').all(|c| c.is_ascii_digit()));
    }

    #[test]
    fn encoder_size_rounds_like_python_then_up_to_even() {
        assert_eq!(encoder_size(768, 1024, 1.0), (768, 1024));
        assert_eq!(encoder_size(765, 767, 1.0), (766, 768));
        // Python round() is half-to-even: 382.5 -> 382, 383.5 -> 384.
        assert_eq!(encoder_size(765, 767, 0.5), (382, 384));
        assert_eq!(frames_size(765, 767, 1.0), (766, 768));
        assert_eq!(frames_size(765, 767, 0.5), (382, 384));
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn fit_pads_odd_sizes_and_resizes_others() {
        let frame = CapturedFrame { width: 3, height: 1, rgb: vec![1, 1, 1, 2, 2, 2, 3, 3, 3] };
        assert_eq!(&*native::fit(&frame, 3, 1), &frame.rgb[..]);
        let padded = native::fit(&frame, 4, 2);
        assert_eq!(&*padded, &[1, 1, 1, 2, 2, 2, 3, 3, 3, 3, 3, 3, 1, 1, 1, 2, 2, 2, 3, 3, 3, 3, 3, 3][..]);
        assert_eq!(native::fit(&frame, 6, 4).len(), 6 * 4 * 3);
    }
}
