//! Browser media for the web build: videos play in an `HTMLVideoElement` whose frames are read
//! back through an offscreen 2D canvas, music plays in an `HTMLAudioElement`, and recordings go
//! through a canvas `captureStream()` into a `MediaRecorder` and are downloaded as a file.
//!
//! The services (`video`, `audio`, `recorder`) keep their command and event contracts and use
//! these types where the desktop build runs ffmpeg or rodio. All of it runs on the page's main
//! thread; the closures the browser calls back are owned by the objects here and released with
//! them.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use eframe::wasm_bindgen::{self, prelude::*, JsCast};
use web_sys::{
    Blob, BlobPropertyBag, CanvasRenderingContext2d, HtmlAnchorElement, HtmlAudioElement, HtmlCanvasElement,
    HtmlMediaElement, HtmlVideoElement, MediaRecorder, MediaRecorderOptions, Url,
};

/// A JS exception or value as text.
pub fn js_error(e: JsValue) -> String {
    if let Some(err) = e.dyn_ref::<js_sys::Error>() {
        return format!("{}: {}", err.name(), err.message());
    }
    e.as_string().unwrap_or_else(|| format!("{e:?}"))
}

fn document() -> Result<web_sys::Document, String> {
    web_sys::window().and_then(|w| w.document()).ok_or_else(|| "no document".to_owned())
}

/// A `blob:` URL for `bytes` (the browser keeps its own copy). Revoke it with [`revoke`].
pub fn object_url(bytes: &[u8], mime: &str) -> Result<String, String> {
    let parts = js_sys::Array::of1(&js_sys::Uint8Array::from(bytes));
    let bag = BlobPropertyBag::new();
    bag.set_type(mime);
    let blob = Blob::new_with_u8_array_sequence_and_options(&parts, &bag).map_err(js_error)?;
    Url::create_object_url_with_blob(&blob).map_err(js_error)
}

pub fn revoke(url: &str) {
    let _ = Url::revoke_object_url(url);
}

/// Local time as `YYYYmmdd_HHMMSS` (Python `time.strftime`), for recording file names.
pub fn local_timestamp() -> String {
    let d = js_sys::Date::new_0();
    format!(
        "{:04}{:02}{:02}_{:02}{:02}{:02}",
        d.get_full_year(),
        d.get_month() + 1,
        d.get_date(),
        d.get_hours(),
        d.get_minutes(),
        d.get_seconds()
    )
}

/// Saves `blob` as `name` through a temporary `<a download>`. The URL is revoked a minute later,
/// once the browser has read the blob.
pub fn download(blob: &Blob, name: &str) -> Result<(), String> {
    let document = document()?;
    let url = Url::create_object_url_with_blob(blob).map_err(js_error)?;
    let a: HtmlAnchorElement = document.create_element("a").map_err(js_error)?.unchecked_into();
    a.set_href(&url);
    a.set_download(name);
    let _ = a.style().set_property("display", "none");
    if let Some(body) = document.body() {
        let _ = body.append_child(&a);
    }
    a.click();
    a.remove();
    let revoke_later = Closure::once_into_js(move || revoke(&url));
    if let Some(w) = web_sys::window() {
        let _ = w.set_timeout_with_callback_and_timeout_and_arguments_0(revoke_later.unchecked_ref(), 60_000);
    }
    Ok(())
}

/// Starts playback; a rejected `play()` (autoplay policy, unsupported source) lands in `error`.
/// An `AbortError` (a pause or new source before playback began) is not an error.
fn start_playback(el: &HtmlMediaElement, error: &Rc<RefCell<Option<String>>>) {
    *error.borrow_mut() = None;
    let promise = match el.play() {
        Ok(p) => p,
        Err(e) => {
            *error.borrow_mut() = Some(js_error(e));
            return;
        }
    };
    let error = error.clone();
    wasm_bindgen_futures::spawn_local(async move {
        if let Err(e) = wasm_bindgen_futures::JsFuture::from(promise).await {
            let text = js_error(e);
            if !text.starts_with("AbortError") {
                log::warn!("media play() failed: {text}");
                *error.borrow_mut() = Some(text);
            }
        }
    });
}

fn media_error(el: &HtmlMediaElement) -> Option<String> {
    let e = el.error()?;
    let what = match e.code() {
        1 => "playback aborted",
        2 => "network error",
        3 => "the browser could not decode it",
        4 => "format not supported by this browser",
        _ => "media error",
    };
    let detail = e.message();
    Some(if detail.is_empty() { what.to_owned() } else { format!("{what} ({detail})") })
}

fn finite(v: f64) -> Option<f64> {
    v.is_finite().then_some(v)
}

/// Longest side of the frames read back from a video: larger videos are scaled down on the
/// canvas (reading back a 4K frame every frame costs more than the dithered canvas can show).
pub const MAX_FRAME_SIDE: u32 = 1280;

/// Frame size read back for a `w` x `h` video.
pub fn readback_size(w: u32, h: u32) -> (u32, u32) {
    let longest = w.max(h).max(1);
    if longest <= MAX_FRAME_SIDE {
        return (w.max(1), h.max(1));
    }
    let s = MAX_FRAME_SIDE as f64 / longest as f64;
    (((w as f64 * s).round() as u32).max(1), ((h as f64 * s).round() as u32).max(1))
}

/// What the `requestVideoFrameCallback` callback saw.
#[derive(Default)]
struct FrameClock {
    /// A frame was presented since the last read.
    new_frame: Cell<bool>,
    /// The callback has fired at least once (else frames are detected by `currentTime`).
    fired: Cell<bool>,
    media_time: Cell<f64>,
    /// Smallest media-time step between presented frames: one frame duration.
    min_step: Cell<f64>,
    handle: Cell<f64>,
}

type FrameCallback = Rc<RefCell<Option<Closure<dyn FnMut(f64, JsValue)>>>>;

/// `video.requestVideoFrameCallback(f)`, where the browser has it. Returns the handle.
fn request_frame_callback(el: &HtmlVideoElement, f: &js_sys::Function) -> Option<f64> {
    let request = js_sys::Reflect::get(el, &JsValue::from_str("requestVideoFrameCallback")).ok()?;
    let request = request.dyn_into::<js_sys::Function>().ok()?;
    request.call1(el, f).ok()?.as_f64()
}

fn cancel_frame_callback(el: &HtmlVideoElement, handle: f64) {
    if let Ok(cancel) = js_sys::Reflect::get(el, &JsValue::from_str("cancelVideoFrameCallback")) {
        if let Ok(cancel) = cancel.dyn_into::<js_sys::Function>() {
            let _ = cancel.call1(el, &JsValue::from_f64(handle));
        }
    }
}

/// A video file playing in a (detached, muted) `<video>` element.
pub struct VideoPlayer {
    el: HtmlVideoElement,
    url: String,
    canvas: HtmlCanvasElement,
    ctx: CanvasRenderingContext2d,
    /// Reused readback buffer (RGBA).
    rgba: Vec<u8>,
    clock: Rc<FrameClock>,
    callback: FrameCallback,
    /// `currentTime` of the last frame read; NaN before the first.
    last_time: f64,
    play_error: Rc<RefCell<Option<String>>>,
}

impl VideoPlayer {
    /// Starts loading `bytes`; playback starts with [`play`](Self::play).
    pub fn open(bytes: &[u8], mime: &str, looping: bool, speed: f64) -> Result<Self, String> {
        let document = document()?;
        let el: HtmlVideoElement = document.create_element("video").map_err(js_error)?.unchecked_into();
        el.set_muted(true); // the desktop player has no sound either (ffmpeg -an), and muted always autoplays
        el.set_preload("auto");
        let _ = el.set_attribute("playsinline", "");
        el.set_loop(looping);
        let canvas: HtmlCanvasElement = document.create_element("canvas").map_err(js_error)?.unchecked_into();
        let attrs = web_sys::ContextAttributes2d::new();
        attrs.set_will_read_frequently(true);
        attrs.set_alpha(false);
        let ctx: CanvasRenderingContext2d = canvas
            .get_context_with_context_options("2d", &attrs)
            .map_err(js_error)?
            .ok_or("no 2D canvas context")?
            .unchecked_into();
        let url = object_url(bytes, mime)?;
        el.set_src(&url);
        el.set_playback_rate(speed);
        el.set_default_playback_rate(speed);

        let clock = Rc::new(FrameClock { min_step: Cell::new(f64::INFINITY), ..Default::default() });
        let callback: FrameCallback = Rc::new(RefCell::new(None));
        let (c, cb, video) = (clock.clone(), callback.clone(), el.clone());
        *callback.borrow_mut() = Some(Closure::new(move |_now: f64, meta: JsValue| {
            let t = js_sys::Reflect::get(&meta, &JsValue::from_str("mediaTime"))
                .ok()
                .and_then(|v| v.as_f64())
                .unwrap_or(f64::NAN);
            let step = t - c.media_time.replace(t);
            if step > 0.002 && step < 0.5 {
                c.min_step.set(c.min_step.get().min(step));
            }
            c.new_frame.set(true);
            c.fired.set(true);
            if let Some(f) = cb.borrow().as_ref() {
                if let Some(h) = request_frame_callback(&video, f.as_ref().unchecked_ref()) {
                    c.handle.set(h);
                }
            }
        }));
        if let Some(f) = callback.borrow().as_ref() {
            if let Some(h) = request_frame_callback(&el, f.as_ref().unchecked_ref()) {
                clock.handle.set(h);
            }
        }
        Ok(Self {
            el,
            url,
            canvas,
            ctx,
            rgba: Vec::new(),
            clock,
            callback,
            last_time: f64::NAN,
            play_error: Rc::new(RefCell::new(None)),
        })
    }

    /// Metadata (size, duration) is known.
    pub fn ready(&self) -> bool {
        self.el.ready_state() >= HtmlMediaElement::HAVE_METADATA && self.el.video_width() > 0
    }

    /// Why the video can't be played (unsupported format, decode error), if it can't.
    pub fn error(&self) -> Option<String> {
        media_error(&self.el)
    }

    /// Why the last `play()` was refused (for example an autoplay policy), if it was.
    pub fn play_error(&self) -> Option<String> {
        self.play_error.borrow().clone()
    }

    pub fn size(&self) -> (u32, u32) {
        (self.el.video_width(), self.el.video_height())
    }

    pub fn duration(&self) -> Option<f64> {
        finite(self.el.duration()).filter(|d| *d > 0.0)
    }

    pub fn time(&self) -> f64 {
        finite(self.el.current_time()).unwrap_or(0.0)
    }

    /// Frame rate measured from presented frames (the element does not report it), or `fallback`.
    pub fn fps(&self, fallback: f64) -> f64 {
        let step = self.clock.min_step.get();
        if step.is_finite() {
            ((1.0 / step).clamp(1.0, 240.0) * 1000.0).round() / 1000.0
        } else {
            fallback
        }
    }

    pub fn playing(&self) -> bool {
        !self.el.paused() && !self.el.ended()
    }

    pub fn ended(&self) -> bool {
        self.el.ended()
    }

    pub fn play(&self) {
        start_playback(&self.el, &self.play_error);
    }

    pub fn pause(&self) {
        let _ = self.el.pause();
    }

    pub fn seek(&self, t: f64) {
        let t = self.duration().map_or(t, |d| t.min(d));
        self.el.set_current_time(t.max(0.0));
    }

    pub fn set_looping(&self, on: bool) {
        self.el.set_loop(on);
    }

    pub fn set_speed(&self, speed: f64) {
        self.el.set_default_playback_rate(speed);
        self.el.set_playback_rate(speed);
    }

    /// The frame on screen as RGB rows, when it changed since the last call (a new frame was
    /// presented, or the video was seeked). `reuse` is a buffer to fill instead of allocating.
    pub fn grab(&mut self, reuse: Option<Vec<u8>>) -> Result<Option<(u32, u32, Vec<u8>)>, String> {
        if self.el.ready_state() < HtmlMediaElement::HAVE_CURRENT_DATA || self.el.video_width() == 0 {
            return Ok(None);
        }
        let time = self.el.current_time();
        let moved = self.last_time.is_nan() || (time - self.last_time).abs() > 1e-6;
        // With frame callbacks, read once per presented frame; else whenever the clock moved.
        let advanced = if self.clock.fired.get() {
            self.clock.new_frame.replace(false) || (self.el.paused() && moved)
        } else {
            moved
        };
        if !advanced {
            return Ok(None);
        }
        let (vw, vh) = self.size();
        let (w, h) = readback_size(vw, vh);
        if self.canvas.width() != w || self.canvas.height() != h {
            self.canvas.set_width(w);
            self.canvas.set_height(h);
        }
        self.ctx
            .draw_image_with_html_video_element_and_dw_and_dh(&self.el, 0.0, 0.0, w as f64, h as f64)
            .map_err(js_error)?;
        let data = self.ctx.get_image_data(0.0, 0.0, w as f64, h as f64).map_err(js_error)?;
        let pixels: js_sys::Uint8ClampedArray =
            js_sys::Reflect::get(&data, &JsValue::from_str("data")).map_err(js_error)?.unchecked_into();
        let n = w as usize * h as usize;
        self.rgba.resize(n * 4, 0);
        pixels.copy_to(&mut self.rgba);
        let mut rgb = reuse.unwrap_or_default();
        rgb.clear();
        rgb.reserve(n * 3);
        for px in self.rgba.chunks_exact(4) {
            rgb.extend_from_slice(&px[..3]);
        }
        self.last_time = time;
        Ok(Some((w, h, rgb)))
    }
}

impl Drop for VideoPlayer {
    fn drop(&mut self) {
        cancel_frame_callback(&self.el, self.clock.handle.get());
        self.callback.borrow_mut().take();
        let _ = self.el.pause();
        let _ = self.el.remove_attribute("src");
        self.el.load(); // releases the decoder
        revoke(&self.url);
    }
}

/// Music in an `<audio>` element (the web counterpart of the rodio player).
pub struct AudioPlayer {
    el: HtmlAudioElement,
    /// The `blob:` URL playing; owned here, revoked when replaced or dropped.
    url: Option<String>,
    stopped: bool,
    play_error: Rc<RefCell<Option<String>>>,
}

impl AudioPlayer {
    pub fn new() -> Result<Self, String> {
        let el = HtmlAudioElement::new().map_err(js_error)?;
        el.set_preload("auto");
        Ok(Self { el, url: None, stopped: true, play_error: Rc::new(RefCell::new(None)) })
    }

    /// Plays `url` (a `blob:` URL this player now owns) from the start.
    pub fn play(&mut self, url: &str, volume: f32, looping: bool) -> Result<(), String> {
        if self.url.as_deref() != Some(url) {
            if let Some(old) = self.url.replace(url.to_owned()) {
                revoke(&old);
            }
            self.el.set_src(url);
        } else {
            self.el.set_current_time(0.0);
        }
        self.el.set_volume(volume.clamp(0.0, 1.0) as f64);
        self.el.set_loop(looping);
        self.stopped = false;
        start_playback(&self.el, &self.play_error);
        Ok(())
    }

    pub fn stop(&mut self) {
        let _ = self.el.pause();
        self.el.set_current_time(0.0);
        self.stopped = true;
    }

    pub fn pause(&self) {
        let _ = self.el.pause();
    }

    pub fn resume(&self) {
        start_playback(&self.el, &self.play_error);
    }

    pub fn set_volume(&self, volume: f32) {
        self.el.set_volume(volume.clamp(0.0, 1.0) as f64);
    }

    pub fn set_looping(&self, looping: bool) {
        self.el.set_loop(looping);
    }

    pub fn finished(&self) -> bool {
        self.stopped || self.url.is_none() || self.el.ended() || self.el.error().is_some()
    }

    pub fn paused(&self) -> bool {
        !self.finished() && self.el.paused()
    }

    pub fn playing(&self) -> bool {
        !self.finished() && !self.paused()
    }

    pub fn position(&self) -> f64 {
        finite(self.el.current_time()).unwrap_or(0.0)
    }

    pub fn duration(&self) -> Option<f64> {
        finite(self.el.duration()).filter(|d| *d > 0.0)
    }

    pub fn error(&self) -> Option<String> {
        media_error(&self.el).or_else(|| self.play_error.borrow().clone())
    }
}

impl Drop for AudioPlayer {
    fn drop(&mut self) {
        let _ = self.el.pause();
        if let Some(url) = self.url.take() {
            revoke(&url);
        }
    }
}

/// Container types tried for recordings, best first: MP4 (H.264) where the browser records it,
/// else WebM.
pub const RECORDING_TYPES: [&str; 6] = [
    "video/mp4;codecs=avc1.42E01E",
    "video/mp4;codecs=avc1",
    "video/mp4",
    "video/webm;codecs=vp9",
    "video/webm;codecs=vp8",
    "video/webm",
];

/// The first of [`RECORDING_TYPES`] this browser can record, if it has `MediaRecorder` at all.
pub fn recording_type() -> Option<&'static str> {
    let has_recorder = js_sys::Reflect::has(&js_sys::global(), &JsValue::from_str("MediaRecorder")).unwrap_or(false);
    if !has_recorder {
        return None;
    }
    RECORDING_TYPES.into_iter().find(|t| MediaRecorder::is_type_supported(t))
}

/// A finished recording, downloaded to the user.
#[derive(Debug, Clone)]
pub struct Saved {
    pub name: String,
    pub size: u64,
    pub mime: String,
}

/// State shared with the recorder's event callbacks.
#[derive(Default)]
struct RecorderShared {
    chunks: RefCell<Vec<Blob>>,
    bytes: Cell<f64>,
    error: RefCell<Option<String>>,
    /// Set by the `stop` event: the download, `Ok(None)` when nothing was recorded, or the error.
    done: RefCell<Option<Result<Option<Saved>, String>>>,
}

fn context_2d(canvas: &HtmlCanvasElement) -> Result<CanvasRenderingContext2d, String> {
    let attrs = web_sys::ContextAttributes2d::new();
    attrs.set_alpha(false);
    Ok(canvas
        .get_context_with_context_options("2d", &attrs)
        .map_err(js_error)?
        .ok_or("no 2D canvas context")?
        .unchecked_into())
}

/// Frames put on an offscreen canvas whose `captureStream()` feeds a `MediaRecorder`. The
/// recorder starts with the first frame (whose size fixes the output size) and records in real
/// time, so pausing pauses the recorder.
pub struct WebRecorder {
    mime: &'static str,
    file_name: String,
    fps: f64,
    bits_per_pixel: f64,
    /// Output canvas, its context and size (created with the first frame).
    output: Option<(HtmlCanvasElement, CanvasRenderingContext2d, (u32, u32))>,
    /// Frames of another size are put here first, then scaled onto the output.
    staging: Option<(HtmlCanvasElement, CanvasRenderingContext2d)>,
    recorder: Option<MediaRecorder>,
    rgba: Vec<u8>,
    shared: Rc<RecorderShared>,
    callbacks: Vec<Closure<dyn FnMut(JsValue)>>,
    paused: bool,
}

impl WebRecorder {
    /// `stem` is the file name without extension (`.mp4` or `.webm` is added for the type).
    pub fn new(stem: &str, fps: f64, bits_per_pixel: f64) -> Result<Self, String> {
        let mime = recording_type().ok_or("this browser cannot record video (no MediaRecorder for MP4 or WebM)")?;
        let ext = if mime.starts_with("video/mp4") { "mp4" } else { "webm" };
        Ok(Self {
            mime,
            file_name: format!("{stem}.{ext}"),
            fps,
            bits_per_pixel,
            output: None,
            staging: None,
            recorder: None,
            rgba: Vec::new(),
            shared: Rc::new(RecorderShared::default()),
            callbacks: Vec::new(),
            paused: false,
        })
    }

    pub fn mime(&self) -> &'static str {
        self.mime
    }

    pub fn file_name(&self) -> &str {
        &self.file_name
    }

    /// Encoded bytes received so far.
    pub fn bytes(&self) -> u64 {
        self.shared.bytes.get() as u64
    }

    /// An error the recorder reported.
    pub fn error(&self) -> Option<String> {
        self.shared.error.borrow().clone()
    }

    fn start(&mut self, size: (u32, u32)) -> Result<(), String> {
        let document = document()?;
        let canvas: HtmlCanvasElement = document.create_element("canvas").map_err(js_error)?.unchecked_into();
        canvas.set_width(size.0);
        canvas.set_height(size.1);
        let ctx = context_2d(&canvas)?;
        let stream = canvas.capture_stream_with_frame_request_rate(self.fps).map_err(js_error)?;
        let options = MediaRecorderOptions::new();
        options.set_mime_type(self.mime);
        let bps = (size.0 as f64 * size.1 as f64 * self.fps * self.bits_per_pixel).clamp(250e3, 40e6);
        options.set_video_bits_per_second(bps as u32);
        // A keyframe every 2 s keeps the file seekable, and lets the MP4 muxer, which cuts
        // fragments at keyframes, hand over data as it records (ignored where unsupported).
        options.set_video_key_frame_interval_duration(2000.0);
        let recorder =
            MediaRecorder::new_with_media_stream_and_media_recorder_options(&stream, &options).map_err(js_error)?;

        let shared = self.shared.clone();
        let on_data = Closure::<dyn FnMut(JsValue)>::new(move |e: JsValue| {
            let Some(blob) = e.unchecked_into::<web_sys::BlobEvent>().data() else { return };
            if blob.size() > 0.0 {
                shared.bytes.set(shared.bytes.get() + blob.size());
                shared.chunks.borrow_mut().push(blob);
            }
        });
        let shared = self.shared.clone();
        let on_error = Closure::<dyn FnMut(JsValue)>::new(move |e: JsValue| {
            let detail = js_sys::Reflect::get(&e, &JsValue::from_str("error")).map(js_error).unwrap_or_default();
            log::error!("MediaRecorder error: {detail}");
            shared.error.borrow_mut().get_or_insert(format!("the browser's recorder failed: {detail}"));
        });
        let (shared, name, fallback_mime) = (self.shared.clone(), self.file_name.clone(), self.mime);
        let rec = recorder.clone();
        let on_stop = Closure::<dyn FnMut(JsValue)>::new(move |_e: JsValue| {
            let mime = Some(rec.mime_type()).filter(|m| !m.is_empty()).unwrap_or_else(|| fallback_mime.to_owned());
            let result = finish(&shared, &name, &mime);
            *shared.done.borrow_mut() = Some(result);
        });
        recorder.set_ondataavailable(Some(on_data.as_ref().unchecked_ref()));
        recorder.set_onerror(Some(on_error.as_ref().unchecked_ref()));
        recorder.set_onstop(Some(on_stop.as_ref().unchecked_ref()));
        recorder.start_with_time_slice(1000).map_err(js_error)?;
        log::info!(
            "recording {} ({}x{} {} @ {} fps, {:.0} kbit/s)",
            self.file_name,
            size.0,
            size.1,
            self.mime,
            self.fps,
            bps / 1e3
        );
        self.callbacks = vec![on_data, on_error, on_stop];
        self.output = Some((canvas, ctx, size));
        self.recorder = Some(recorder);
        Ok(())
    }

    /// Puts a `w` x `h` RGB frame on the recording canvas (`target` is the output size, fixed by
    /// the first frame).
    pub fn push(&mut self, w: u32, h: u32, rgb: &[u8], target: (u32, u32)) -> Result<(), String> {
        if self.recorder.is_none() {
            self.start(target)?;
        }
        let Some((_, ctx, size)) = &self.output else { return Ok(()) };
        self.rgba.clear();
        self.rgba.reserve(w as usize * h as usize * 4);
        for px in rgb.chunks_exact(3) {
            self.rgba.extend_from_slice(&[px[0], px[1], px[2], 255]);
        }
        let image = web_sys::ImageData::new_with_u8_clamped_array_and_sh(wasm_bindgen::Clamped(&self.rgba[..]), w, h)
            .map_err(js_error)?;
        if (w, h) == *size {
            return ctx.put_image_data(&image, 0.0, 0.0).map_err(js_error);
        }
        // Another size (odd canvas sizes, quality scale, canvas changed mid-recording): scale it.
        if self.staging.as_ref().is_none_or(|(c, _)| (c.width(), c.height()) != (w, h)) {
            let canvas: HtmlCanvasElement = document()?.create_element("canvas").map_err(js_error)?.unchecked_into();
            canvas.set_width(w);
            canvas.set_height(h);
            let sctx = context_2d(&canvas)?;
            self.staging = Some((canvas, sctx));
        }
        let (staging, sctx) = self.staging.as_ref().expect("staging canvas created above");
        sctx.put_image_data(&image, 0.0, 0.0).map_err(js_error)?;
        ctx.draw_image_with_html_canvas_element_and_dw_and_dh(staging, 0.0, 0.0, size.0 as f64, size.1 as f64)
            .map_err(js_error)
    }

    pub fn set_paused(&mut self, paused: bool) {
        if self.paused == paused {
            return;
        }
        self.paused = paused;
        if let Some(r) = &self.recorder {
            let _ = if paused { r.pause() } else { r.resume() };
        }
    }

    /// Stops; the file is assembled and downloaded when the browser delivers the last data (see
    /// [`result`](Self::result)).
    pub fn stop(&mut self) {
        match &self.recorder {
            Some(r) if r.state() != web_sys::RecordingState::Inactive => {
                if let Err(e) = r.stop() {
                    *self.shared.done.borrow_mut() = Some(Err(js_error(e)));
                }
            }
            Some(_) => {}
            None => *self.shared.done.borrow_mut() = Some(Ok(None)),
        }
    }

    /// The outcome once stopped and finished: the downloaded file, `None` if nothing was recorded.
    pub fn result(&self) -> Option<Result<Option<Saved>, String>> {
        self.shared.done.borrow().clone()
    }
}

impl Drop for WebRecorder {
    fn drop(&mut self) {
        if let Some(r) = &self.recorder {
            r.set_ondataavailable(None);
            r.set_onerror(None);
            r.set_onstop(None);
            if r.state() != web_sys::RecordingState::Inactive {
                let _ = r.stop();
            }
        }
    }
}

/// Assembles the recorded chunks and downloads them.
fn finish(shared: &RecorderShared, name: &str, mime: &str) -> Result<Option<Saved>, String> {
    if let Some(e) = shared.error.borrow().clone() {
        return Err(e);
    }
    let chunks = std::mem::take(&mut *shared.chunks.borrow_mut());
    if chunks.is_empty() {
        return Ok(None);
    }
    let parts = js_sys::Array::new();
    for c in &chunks {
        parts.push(c);
    }
    let bag = BlobPropertyBag::new();
    bag.set_type(mime);
    let blob = Blob::new_with_blob_sequence_and_options(&parts, &bag).map_err(js_error)?;
    download(&blob, name)?;
    Ok(Some(Saved { name: name.to_owned(), size: blob.size() as u64, mime: mime.to_owned() }))
}
