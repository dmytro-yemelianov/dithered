//! Web entry point (wasm32): the same kernel, services, renderer and UI on a `<canvas>` with
//! WebGL2. Assets are bundled into the binary, and page scripts or browser agents control the
//! app through `window.dithergl.call(method, params)` (returns a Promise), the in-page
//! counterpart of the native JSON-RPC API.
//!
//! Files dropped on the canvas or picked with File > Open (a hidden `<input type=file>`) are
//! read into memory and opened like on the desktop (see `crate::dropped`); page scripts can do
//! the same with `window.dithergl.openFile(name, bytes)`. Video, audio and recording use the
//! browser's media elements and `MediaRecorder` ([`media`]).

pub mod media;

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use dither_kernel::{Error, Value};
use eframe::egui;
use eframe::wasm_bindgen::{self, prelude::*};

use crate::store::{AssetStore, EmbeddedStore, LayeredStore};

macro_rules! bundle {
    ($($path:literal),* $(,)?) => {
        &[$(($path, include_bytes!(concat!("../../../assets/", $path)) as &[u8])),*]
    };
}

/// Assets shipped with the web build (images and every shader asset with its card).
static BUNDLED: &[(&str, &[u8])] = bundle![
    "lisa.jpg",
    "shaders/basic_gradient.glsl",
    "shaders/basic_gradient.json",
    "shaders/plasma_effect.glsl",
    "shaders/plasma_effect.json",
    "shaders/pulsing_circle.glsl",
    "shaders/pulsing_circle.json",
    "shaders/shader.glsl",
    "shaders/shader.json",
    "shaders/star_nest.glsl",
    "shaders/star_nest.json",
    "shaders/voxel_wireframe.glsl",
    "shaders/voxel_wireframe.json",
];

type Pending = Rc<RefCell<Vec<(String, Value, std::sync::mpsc::Sender<Result<Value, Error>>)>>>;

thread_local! {
    static QUEUE: Pending = Rc::new(RefCell::new(Vec::new()));
    static WAKE: RefCell<Option<eframe::egui::Context>> = const { RefCell::new(None) };
    /// Files read from the file chooser or `openFile`, waiting for `crate::dropped::handle`.
    static PICKED: RefCell<Vec<egui::DroppedFile>> = const { RefCell::new(Vec::new()) };
}

fn wake() {
    WAKE.with(|w| {
        if let Some(ctx) = w.borrow().as_ref() {
            ctx.request_repaint();
        }
    });
}

/// Files picked or opened by a page script since the last frame.
pub fn take_picked_files() -> Vec<egui::DroppedFile> {
    PICKED.with(|p| std::mem::take(&mut *p.borrow_mut()))
}

fn push_picked(name: String, mime: String, bytes: Vec<u8>) {
    log::info!("read {name} ({} bytes)", bytes.len());
    PICKED.with(|p| {
        p.borrow_mut().push(egui::DroppedFile { name, mime, bytes: Some(bytes.into()), ..Default::default() })
    });
    wake();
}

/// `dithergl.openFile(name, bytes)`: opens a file (a `Uint8Array`) exactly like dropping it on
/// the canvas: it is added as `opened/<name>` and loaded on the next frame.
#[wasm_bindgen(js_name = openFile)]
pub fn open_file(name: String, bytes: Vec<u8>) {
    push_picked(name, String::new(), bytes);
}

/// Shows the browser's file chooser (File > Open). Must run while the click that asked for it
/// still counts as a user gesture, which it does when called from that frame.
pub fn pick_files(accept: &str) -> Result<(), JsValue> {
    let document = web_sys::window().and_then(|w| w.document()).ok_or("no document")?;
    let input: web_sys::HtmlInputElement = document.create_element("input")?.dyn_into()?;
    input.set_type("file");
    input.set_multiple(true);
    input.set_accept(accept);
    input.style().set_property("display", "none")?;
    if let Some(body) = document.body() {
        body.append_child(&input)?;
    }
    let chosen = input.clone();
    let on_change = Closure::once_into_js(move || {
        let files = chosen.files();
        chosen.remove();
        let Some(files) = files else { return };
        for file in (0..files.length()).filter_map(|i| files.get(i)) {
            wasm_bindgen_futures::spawn_local(async move {
                match wasm_bindgen_futures::JsFuture::from(file.array_buffer()).await {
                    Ok(buffer) => push_picked(file.name(), file.type_(), js_sys::Uint8Array::new(&buffer).to_vec()),
                    Err(e) => log::error!("cannot read {}: {e:?}", file.name()),
                }
            });
        }
    });
    input.add_event_listener_with_callback("change", on_change.unchecked_ref())?;
    let cancelled = input.clone();
    let on_cancel = Closure::once_into_js(move || cancelled.remove());
    input.add_event_listener_with_callback("cancel", on_cancel.unchecked_ref())?;
    input.click();
    Ok(())
}

/// The host side of `window.dithergl`: drains calls queued by page scripts each frame.
pub fn drain_into(host: &mut crate::host::Host) {
    QUEUE.with(|q| {
        for (method, params, reply) in q.borrow_mut().drain(..) {
            host.enqueue(method, params, reply);
        }
    });
}

/// `dithergl.call(method, params)`: runs a command on the next frame and resolves with its result.
#[wasm_bindgen(js_name = call)]
pub fn js_call(method: String, params: JsValue) -> js_sys::Promise {
    let params: Value = if params.is_undefined() || params.is_null() {
        Value::Null
    } else {
        js_sys::JSON::stringify(&params)
            .ok()
            .and_then(|s| s.as_string())
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or(Value::Null)
    };
    let (tx, rx) = std::sync::mpsc::channel();
    QUEUE.with(|q| q.borrow_mut().push((method, params, tx)));
    wake();
    wasm_bindgen_futures::future_to_promise(async move {
        loop {
            match rx.try_recv() {
                Ok(Ok(v)) => return Ok(js_sys::JSON::parse(&v.to_string()).unwrap_or(JsValue::NULL)),
                Ok(Err(e)) => return Err(js_sys::JSON::parse(&e.to_json().to_string()).unwrap_or(JsValue::NULL)),
                Err(std::sync::mpsc::TryRecvError::Disconnected) => return Err(JsValue::from_str("app closed")),
                Err(std::sync::mpsc::TryRecvError::Empty) => sleep_frame().await,
            }
        }
    })
}

async fn sleep_frame() {
    let promise = js_sys::Promise::new(&mut |resolve, _| {
        if let Some(w) = web_sys::window() {
            let _ = w.set_timeout_with_callback_and_timeout_and_arguments_0(&resolve, 16);
        }
    });
    let _ = wasm_bindgen_futures::JsFuture::from(promise).await;
}

/// Whether the page matches a CSS media query.
fn media_matches(query: &str) -> bool {
    web_sys::window().and_then(|w| w.match_media(query).ok().flatten()).is_some_and(|m| m.matches())
}

/// Starts the app on `<canvas id="canvas_id">`.
#[wasm_bindgen]
pub async fn start(canvas_id: String) -> Result<(), JsValue> {
    eframe::WebLogger::init(log::LevelFilter::Info).ok();
    let document = web_sys::window().and_then(|w| w.document()).ok_or("no document")?;
    let canvas = document
        .get_element_by_id(&canvas_id)
        .ok_or_else(|| JsValue::from_str(&format!("no element #{canvas_id}")))?
        .dyn_into::<web_sys::HtmlCanvasElement>()?;
    let (touch, portrait) = (media_matches("(pointer: coarse)"), media_matches("(orientation: portrait)"));
    // The canvas shrinks to the room it has, so on touch screens it may as well fill it.
    let (pixel_width, pixel_height) = if touch && portrait { (192, 256) } else { (256, 192) };
    let scale = if touch { crate::services::state::MAX_SCALE } else { 3 };
    let cfg = crate::config::Config { pixel_width, pixel_height, scale, ..Default::default() };
    // Opened files (drag and drop, File > Open, `add_asset`) layer over the bundled assets.
    let base: Arc<dyn AssetStore> = Arc::new(EmbeddedStore { files: BUNDLED });
    let store: Arc<dyn AssetStore> = Arc::new(LayeredStore::new(base));
    eframe::WebRunner::new()
        .start(
            canvas,
            eframe::WebOptions::default(),
            Box::new(move |cc| {
                WAKE.with(|w| *w.borrow_mut() = Some(cc.egui_ctx.clone()));
                let kernel = crate::build_kernel(&cfg, store.clone());
                let mut host = crate::host::Host::new(cc, kernel, store)?;
                if touch {
                    host.ui.touch = true;
                    crate::ui::style(&cc.egui_ctx, true);
                }
                Ok(Box::new(host))
            }),
        )
        .await
}
