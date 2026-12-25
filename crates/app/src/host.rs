//! The display host: the eframe app that owns the window, the GL context and the renderer,
//! pumps the kernel once per frame and turns kernel events into GPU work.

use std::sync::mpsc::Receiver;
use std::sync::{Arc, Mutex};

use dither_kernel::{json, Error, Event, Kernel, Value};
use dither_render::{glow, Filter, Frame, Renderer, Viewport};
use eframe::egui;
use eframe::egui_glow;

use crate::services::assets::SourceImage;
use crate::services::palette::PaletteService;
use crate::services::state::StateService;
use crate::services::system::HOST_COMMANDS;
use crate::store::AssetStore;
use crate::{input, ui};

/// A call waiting for its reply (API requests, deferred screenshots).
pub type Reply = std::sync::mpsc::Sender<Result<Value, Error>>;

pub struct Host {
    pub kernel: Kernel,
    renderer: Arc<Mutex<Option<Renderer>>>,
    gl: Arc<glow::Context>,
    store: Arc<dyn AssetStore>,
    events: Receiver<Event>,
    pub ui: ui::UiState,
    input: input::InputState,
    requests: Vec<(String, Value, Reply)>,
    #[cfg(not(target_arch = "wasm32"))]
    api: Option<(crate::api::ApiServer, Receiver<crate::api::ApiRequest>)>,
    /// Last viewport (framebuffer pixels) and points-per-canvas-pixel, for mouse mapping.
    pub viewport: Option<Viewport>,
    pub canvas_scale_points: f32,
    /// Centre of the canvas on screen (points).
    pub canvas_centre: egui::Pos2,
    window_px: [u32; 2],
    quit: bool,
    script: crate::script::Script,
    /// `DITHERGL_FIXED_TIME`: render every frame at this shader time (deterministic tests).
    fixed_time: Option<f32>,
    /// `DITHERGL_BENCH`: per-frame work time (update + render, GPU finished), in seconds.
    bench: Option<Vec<f64>>,
}

/// Where the canvas goes in the window: `pixel × scale` points, centred. Unlike the Python
/// app (which let the canvas overflow off-screen), a canvas larger than the window is
/// shrunk to fit, keeping its aspect.
pub fn compute_viewport(window_px: [u32; 2], pixel: (u32, u32), scale: u32, pixels_per_point: f32) -> Viewport {
    let want_w = (pixel.0 * scale) as f32 * pixels_per_point;
    let want_h = (pixel.1 * scale) as f32 * pixels_per_point;
    let fit = (window_px[0] as f32 / want_w).min(window_px[1] as f32 / want_h).min(1.0);
    let (w, h) = ((want_w * fit).round().max(1.0) as i32, (want_h * fit).round().max(1.0) as i32);
    Viewport { x: ((window_px[0] as i32 - w) / 2).max(0), y: ((window_px[1] as i32 - h) / 2).max(0), w, h }
}

impl Host {
    pub fn new(cc: &eframe::CreationContext<'_>, kernel: Kernel, store: Arc<dyn AssetStore>) -> Result<Self, String> {
        let gl = cc.gl.clone().ok_or("eframe was not started with the glow renderer")?;
        let es = cfg!(target_arch = "wasm32") || glow::HasContext::version(gl.as_ref()).is_embedded;
        let (pw, ph) =
            kernel.service::<StateService>().map(|s| (s.view.pixel_width, s.view.pixel_height)).unwrap_or((192, 256));
        let renderer = unsafe { Renderer::new(&gl, es, pw, ph)? };
        log::info!(
            "renderer ready: {} ({}), canvas {pw}x{ph}",
            if es { "GLSL ES 3.00" } else { "GLSL 330" },
            gl_version_string(&gl)
        );
        let mut kernel = kernel;
        let events = kernel.listen("*");
        let ctx = cc.egui_ctx.clone();
        kernel.set_waker(move || ctx.request_repaint());
        crate::ui::style(&cc.egui_ctx, false);
        Ok(Self {
            kernel,
            renderer: Arc::new(Mutex::new(Some(renderer))),
            gl,
            store,
            events,
            ui: ui::UiState::default(),
            input: input::InputState::default(),
            requests: Vec::new(),
            #[cfg(not(target_arch = "wasm32"))]
            api: None,
            viewport: None,
            canvas_scale_points: 1.0,
            canvas_centre: egui::Pos2::ZERO,
            window_px: [1, 1],
            quit: false,
            script: crate::script::Script::from_env(),
            fixed_time: fixed_time_from_env(),
            bench: bench_from_env(),
        })
    }

    /// Starts the JSON-RPC server (native).
    #[cfg(not(target_arch = "wasm32"))]
    pub fn start_api(&mut self, cfg: &crate::api::ApiConfig) {
        if !cfg.enabled {
            log::info!("Control API not started (disabled)");
            return;
        }
        let (tx, rx) = std::sync::mpsc::channel();
        let catalog = Arc::new(self.kernel.describe());
        let waker = self.kernel.waker().unwrap_or_else(|| Arc::new(|| {}));
        match crate::api::ApiServer::start(cfg, catalog.clone(), tx, waker) {
            Ok(server) => {
                log::info!("Control API listening on http://{}/rpc ({} commands)", server.address(), catalog.len());
                self.api = Some((server, rx));
            }
            Err(e) => log::warn!("Control API not started: {e}"),
        }
    }

    /// Runs a command for a transport (API, MCP, page scripts): like [`run`](Self::run), but
    /// every mutating command replies with the new `get_state`, as in the Python API, so a
    /// caller sees the effect without a second round trip. The command's own reply is in `result`.
    pub fn call(&mut self, ctx: &egui::Context, method: &str, params: Value) -> Result<Value, Error> {
        let mutates = self.kernel.command(method).is_some_and(|c| c.mutates) && method != "quit";
        let result = self.run(ctx, method, params)?;
        if mutates {
            return Ok(with_result(self.kernel.call("get_state", Value::Null)?, result));
        }
        Ok(result)
    }

    /// Runs a command: host commands here, the rest through the kernel.
    pub fn run(&mut self, ctx: &egui::Context, method: &str, params: Value) -> Result<Value, Error> {
        if HOST_COMMANDS.contains(&method) {
            let spec =
                self.kernel.command(method).ok_or_else(|| Error::not_found(format!("Unknown command: {method}")))?;
            let params = spec.validate(params)?;
            return match method {
                "screenshot" => self.screenshot(&params),
                "quit" => {
                    self.quit = true;
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    Ok(json!({"closing": true}))
                }
                "services" => Ok(json!(self
                    .kernel
                    .services()
                    .into_iter()
                    .map(|(name, restarts)| json!({"name": name, "restarts": restarts}))
                    .collect::<Vec<_>>())),
                _ => unreachable!(),
            };
        }
        self.kernel.call(method, params)
    }

    /// Fire-and-forget command from the UI or a hotkey; errors become notices.
    pub fn send(&mut self, ctx: &egui::Context, method: &str, params: Value) {
        if let Err(e) = self.run(ctx, method, params) {
            log::warn!("{method}: {e}");
            self.ui.notice(format!("{method}: {}", e.message));
        }
    }

    fn screenshot(&mut self, params: &Value) -> Result<Value, Error> {
        let region = params["region"].as_str().unwrap_or("window");
        let max_width = params["max_width"].as_u64().unwrap_or(1024) as u32;
        let guard = self.renderer.lock().map_err(|_| Error::failed("renderer lock poisoned"))?;
        let r = guard.as_ref().ok_or_else(|| Error::failed("renderer not ready"))?;
        let (sw, sh) = r.screen_size().ok_or_else(|| Error::failed("no frame rendered yet"))?;
        let (w, h, rgb) = if region == "pixels" {
            let (w, h) = r.pixel_size();
            (w, h, r.read_canvas(&self.gl))
        } else {
            let (x, y, w, h) = match (region, self.viewport) {
                ("canvas", Some(vp)) => (vp.x, vp.y, vp.w as u32, vp.h as u32),
                _ => (0, 0, sw, sh),
            };
            r.read_screen(&self.gl, x, y, w, h).ok_or_else(|| Error::failed("empty capture region"))?
        };
        drop(guard);
        let mut img = image::RgbImage::from_raw(w, h, rgb).ok_or_else(|| Error::failed("bad capture buffer"))?;
        if img.width() > max_width {
            let nh = ((img.height() as f32) * max_width as f32 / img.width() as f32).round().max(1.0) as u32;
            img = image::imageops::resize(&img, max_width, nh, image::imageops::FilterType::Triangle);
        }
        let mut png = Vec::new();
        img.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .map_err(|e| Error::failed(e.to_string()))?;
        Ok(
            json!({"mime": "image/png", "width": img.width(), "height": img.height(), "data": crate::base64::encode(&png)}),
        )
    }

    fn with_renderer(&self, f: impl FnOnce(&mut Renderer, &glow::Context)) {
        if let Ok(mut guard) = self.renderer.lock() {
            if let Some(r) = guard.as_mut() {
                f(r, &self.gl);
            }
        }
    }

    fn handle_events(&mut self, ctx: &egui::Context) {
        while let Ok(event) = self.events.try_recv() {
            match event.topic.as_str() {
                "source.loaded" | "source.frame" => {
                    if let Some(img) = event.get::<SourceImage>() {
                        // Stills filter linearly (Python LINEAR); video frames use NEAREST.
                        let filter = if event.topic == "source.frame" { Filter::Nearest } else { Filter::Linear };
                        self.with_renderer(|r, gl| {
                            if r.has_shader_asset() {
                                r.clear_shader_asset(gl);
                            }
                            if let Err(e) = r.set_image(gl, img.width, img.height, 3, &img.rgb, filter) {
                                log::error!("image upload failed: {e}");
                            }
                        });
                    }
                }
                "source.shader" => self.load_shader_asset(&event.data),
                "shader.uniform" => {
                    let name = event.data["name"].as_str().unwrap_or_default().to_owned();
                    self.set_shader_uniform(&name, json_floats(&event.data["value"]));
                }
                "state.canvas_resized" => {
                    let (w, h, s) = (
                        event.data["pixel_width"].as_u64().unwrap_or(192) as u32,
                        event.data["pixel_height"].as_u64().unwrap_or(256) as u32,
                        event.data["scale"].as_u64().unwrap_or(4) as u32,
                    );
                    self.with_renderer(|r, gl| {
                        if let Err(e) = r.resize(gl, w, h) {
                            log::error!("canvas resize failed: {e}");
                        }
                    });
                    if !ctx.input(|i| i.viewport().fullscreen.unwrap_or(false)) {
                        ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(egui::vec2(
                            (w * s) as f32,
                            (h * s) as f32,
                        )));
                    }
                }
                "window.fullscreen" => {
                    let on = event.data["fullscreen"].as_bool().unwrap_or(false);
                    ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(on));
                }
                "window.close" => {
                    self.quit = true;
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
                "notice" => {
                    if let Some(text) = event.data["text"].as_str() {
                        self.ui.notice(text.to_owned());
                    }
                }
                "overlay.quote" | "overlay.menu" => {
                    let img = event.get::<dither_core::RgbaImage>();
                    let menu = event.topic == "overlay.menu";
                    self.with_renderer(|r, gl| {
                        let data = img.as_ref().map(|i| (i.width, i.height, i.data.as_slice()));
                        let res = if menu { r.set_menu(gl, data) } else { r.set_quote(gl, data) };
                        if let Err(e) = res {
                            log::error!("overlay upload failed: {e}");
                        }
                    });
                }
                _ => {}
            }
        }
    }

    fn load_shader_asset(&mut self, data: &Value) {
        let source = data["source"].as_str().unwrap_or_default().to_owned();
        let path = data["path"].as_str().unwrap_or_default().to_owned();
        let dir = path.rsplit_once('/').map(|(d, _)| d.to_owned()).unwrap_or_default();
        let card = &data["card"];
        let mut uniforms = Vec::new();
        for ctrl in card["controls"].as_array().into_iter().flatten() {
            if let (Some(name), Some(default)) = (ctrl["uniform"].as_str(), ctrl.get("default")) {
                uniforms.push((name.to_owned(), json_floats(default)));
            }
        }
        let mut inputs = Vec::new();
        for ch in 1..=3 {
            let key = format!("iChannel{ch}");
            let Some(src) = card["inputs"][&key].as_str() else { continue };
            let bytes = [src.to_owned(), format!("{dir}/{src}"), format!("textures/{src}")]
                .iter()
                .find_map(|p| self.store.read_path(p).ok());
            match bytes.map(|b| SourceImage::decode(&b, src)) {
                Some(Ok(img)) => inputs.push((key, img.width, img.height, img.rgb)),
                _ => log::warn!("shader input {key}: {src} not found"),
            }
        }
        let store = self.store.clone();
        let lookup = move |inc: &str| -> Option<String> {
            let rel = if dir.is_empty() { inc.to_owned() } else { format!("{dir}/{inc}") };
            store
                .read_path(&rel)
                .or_else(|_| store.read_path(inc))
                .ok()
                .map(|b| String::from_utf8_lossy(&b).into_owned())
        };
        let mut result = Ok(());
        self.with_renderer(|r, gl| {
            result = r.load_shader_asset(gl, &source, &lookup, uniforms, inputs);
            if result.is_ok() {
                r.clear_image(gl); // on failure the picture stays
            }
        });
        let answer = json!({"generation": data["generation"], "path": path});
        match result {
            Ok(()) => self.kernel.publish("shader.loaded", answer),
            Err(e) => {
                log::error!("shader asset {path}: {e}");
                self.ui.notice(format!("Shader failed to compile: {}", first_line(&e)));
                self.kernel.publish("shader.failed", answer);
            }
        }
        // At once: a video still open must close before its next frame replaces the shader.
        self.kernel.deliver();
    }

    /// Sets a shader-asset control uniform (UI sliders).
    pub fn set_shader_uniform(&self, name: &str, values: Vec<f32>) {
        self.with_renderer(|r, _| {
            r.set_shader_uniform(name, values);
        });
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn handle_api(&mut self) {
        if let Some((_, rx)) = &self.api {
            while let Ok(req) = rx.try_recv() {
                self.requests.push((req.method, req.params, req.reply));
            }
        }
    }

    #[cfg(target_arch = "wasm32")]
    fn handle_api(&mut self) {
        crate::web::drain_into(self);
    }

    /// Runs queued requests (from the API, or `crate::web` on wasm).
    fn run_requests(&mut self, ctx: &egui::Context) {
        for (method, params, reply) in std::mem::take(&mut self.requests) {
            let result = self.call(ctx, &method, params);
            let _ = reply.send(result);
        }
    }

    /// Queues a call that runs on the next frame (used by in-page scripts on the web).
    pub fn enqueue(&mut self, method: String, params: Value, reply: Reply) {
        self.requests.push((method, params, reply));
    }

    fn render(&mut self, ctx: &egui::Context) {
        let ppp = ctx.pixels_per_point();
        let screen = ctx.content_rect();
        let window_px =
            [(screen.width() * ppp).round().max(1.0) as u32, (screen.height() * ppp).round().max(1.0) as u32];
        self.window_px = window_px;
        let Some(state) = self.kernel.service::<StateService>() else { return };
        let view = state.view.clone();
        let params = state.render_params();
        let effects = state.effects.clone();
        let colors = self.kernel.service::<PaletteService>().map(|p| p.colors()).unwrap_or_default();
        // The touch layout docks its panels, so the canvas gets the room they leave free.
        let area = if self.ui.touch { self.ui.canvas_rect.intersect(screen) } else { screen };
        let px = |v: f32| (v * ppp).round().max(0.0) as u32;
        let area_px = [px(area.width()).max(1), px(area.height()).max(1)];
        let mut vp = compute_viewport(area_px, (view.pixel_width, view.pixel_height), view.scale, ppp);
        vp.x += px(area.min.x - screen.min.x) as i32;
        vp.y += px(area.min.y - screen.min.y) as i32;
        self.canvas_centre = area.center();
        self.viewport = Some(vp);
        self.canvas_scale_points = vp.w as f32 / ppp / view.pixel_width.max(1) as f32;
        let time = self.fixed_time.unwrap_or_else(|| ctx.input(|i| i.time) as f32);
        let show_menu = self.ui.menu_visible;
        self.with_renderer(|r, gl| {
            if r.pixel_size() != (view.pixel_width, view.pixel_height) {
                let _ = r.resize(gl, view.pixel_width, view.pixel_height);
            }
            r.set_palette(&colors);
            r.render(
                gl,
                &Frame {
                    window: window_px,
                    viewport: Some(vp),
                    time,
                    params: &params,
                    effects: &effects,
                    show_menu,
                    show_border: false,
                },
            );
        });
    }

    /// Queues the paint callback that copies the rendered frame under the UI. Registered at
    /// the start of the frame so it comes before the panels, which share the background layer.
    fn present_under_ui(&self, ctx: &egui::Context) {
        let screen = ctx.content_rect();
        let renderer = self.renderer.clone();
        let callback = egui_glow::CallbackFn::new(move |_info, painter| {
            if let Ok(guard) = renderer.lock() {
                if let Some(r) = guard.as_ref() {
                    r.present(painter.gl(), painter.intermediate_fbo());
                }
            }
        });
        ctx.layer_painter(egui::LayerId::background())
            .add(egui::PaintCallback { rect: screen, callback: Arc::new(callback) });
    }

    /// Hook for per-frame capture (recording): returns the viewport pixels when asked.
    pub fn capture_canvas(&self) -> Option<(u32, u32, Vec<u8>)> {
        let vp = self.viewport?;
        let guard = self.renderer.lock().ok()?;
        guard.as_ref()?.read_screen(&self.gl, vp.x, vp.y, vp.w as u32, vp.h as u32)
    }

    pub fn window_px(&self) -> [u32; 2] {
        self.window_px
    }

    pub fn input_mut(&mut self) -> &mut input::InputState {
        &mut self.input
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn bench_from_env() -> Option<Vec<f64>> {
    std::env::var("DITHERGL_BENCH").ok().map(|_| Vec::with_capacity(4096))
}

#[cfg(target_arch = "wasm32")]
fn bench_from_env() -> Option<Vec<f64>> {
    None
}

#[cfg(not(target_arch = "wasm32"))]
fn fixed_time_from_env() -> Option<f32> {
    std::env::var("DITHERGL_FIXED_TIME").ok().and_then(|v| v.parse().ok())
}

#[cfg(target_arch = "wasm32")]
fn fixed_time_from_env() -> Option<f32> {
    None
}

/// The reply to a mutating command: the new state, with the command's own reply (if it has one)
/// as `result`.
fn with_result(mut state: Value, result: Value) -> Value {
    if !result.is_null() {
        state["result"] = result;
    }
    state
}

fn json_floats(v: &Value) -> Vec<f32> {
    match v {
        Value::Array(a) => a.iter().filter_map(Value::as_f64).map(|f| f as f32).collect(),
        Value::Bool(b) => vec![*b as i32 as f32],
        other => other.as_f64().map(|f| vec![f as f32]).unwrap_or_default(),
    }
}

fn first_line(s: &str) -> &str {
    s.lines().find(|l| !l.trim().is_empty()).unwrap_or(s)
}

fn gl_version_string(gl: &glow::Context) -> String {
    use glow::HasContext;
    unsafe { gl.get_parameter_string(glow::VERSION) }
}

impl eframe::App for Host {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        #[cfg(not(target_arch = "wasm32"))]
        let bench_start = std::time::Instant::now();
        let now = ctx.input(|i| i.time);
        self.present_under_ui(ctx);
        self.kernel.pump(now);
        self.handle_events(ctx);
        self.handle_api();
        self.run_requests(ctx);
        self.handle_events(ctx);
        crate::dropped::handle(self, ctx);
        input::handle(self, ctx);
        ui::draw(self, ctx);
        self.ui.canvas_rect = ctx.available_rect();
        input::after_ui(ctx);
        self.handle_events(ctx);
        self.render(ctx);
        crate::capture::after_render(self, now);
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(times) = &mut self.bench {
            unsafe { glow::HasContext::finish(self.gl.as_ref()) };
            if times.is_empty() {
                if let Some(start) = crate::START.get() {
                    log::info!("[bench] first frame after {:.3} s", start.elapsed().as_secs_f64());
                }
            }
            times.push(bench_start.elapsed().as_secs_f64());
        }
        if !self.script.is_empty() {
            let steps = self.script.due();
            crate::script::run(self, ctx, steps);
        }
        if let Some(sys) = self.kernel.service_mut::<crate::services::system::SystemService>() {
            let size = ctx.content_rect().size();
            sys.window_size = [size.x.round() as u32, size.y.round() as u32];
        }
        // Effects animate with time, so render continuously (vsync paces it), like the Python loop.
        ctx.request_repaint();
    }

    fn on_exit(&mut self, gl: Option<&glow::Context>) {
        if let Some(times) = &self.bench {
            let mut ts: Vec<f64> = times.iter().skip(30).copied().collect();
            ts.sort_by(f64::total_cmp);
            if !ts.is_empty() {
                let mean = ts.iter().sum::<f64>() / ts.len() as f64;
                log::info!(
                    "[bench] frames {} mean {:.2} ms p50 {:.2} ms p95 {:.2} ms",
                    ts.len(),
                    mean * 1e3,
                    ts[ts.len() / 2] * 1e3,
                    ts[ts.len() * 95 / 100] * 1e3
                );
            }
        }
        // Finalise a recording in progress (the Python app lost it at quit).
        if let Some(rec) = self.kernel.service_mut::<crate::services::recorder::RecorderService>() {
            rec.shutdown();
        }
        if let (Some(gl), Ok(mut guard)) = (gl, self.renderer.lock()) {
            if let Some(mut r) = guard.take() {
                r.destroy(gl);
            }
        }
        #[cfg(not(target_arch = "wasm32"))]
        if let Some((server, _)) = self.api.take() {
            server.stop();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn action_replies_carry_the_state_and_the_own_result() {
        let state = json!({"zoom": 1.0});
        let reply = with_result(state.clone(), json!({"settings": {"fps": 30}}));
        assert_eq!(reply, json!({"zoom": 1.0, "result": {"settings": {"fps": 30}}}));
        assert_eq!(with_result(state.clone(), Value::Null), state, "nothing to add");
    }

    #[test]
    fn viewport_is_centred_and_fits() {
        // 192x256 at scale 4 in a 1024x768 window: too tall, so it shrinks to 576x768.
        assert_eq!(compute_viewport([1024, 768], (192, 256), 4, 1.0), Viewport { x: 224, y: 0, w: 576, h: 768 });
        // Fits: centred with integer offsets.
        assert_eq!(compute_viewport([1200, 900], (256, 192), 4, 1.0), Viewport { x: 88, y: 66, w: 1024, h: 768 });
        // HiDPI: points times pixels-per-point.
        assert_eq!(compute_viewport([2400, 1800], (256, 192), 4, 2.0), Viewport { x: 176, y: 132, w: 2048, h: 1536 });
    }
}
