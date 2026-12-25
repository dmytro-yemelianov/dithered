//! Scripted runs for testing without a screen or the API: `DITHERGL_SCRIPT=steps.json`.
//!
//! The file is a list of steps, each run on its frame number:
//! `{"frame": 10, "call": "set_dither_mode", "params": {"mode": 1}}`,
//! `{"frame": 30, "screenshot": "out.png", "region": "canvas", "max_width": 4096}`,
//! `{"frame": 35, "expect": "ref.png", "region": "pixels"}` compares the frame with a
//! reference image (see `tools/parity`; `DITHERGL_EXPECT_DIR` picks another reference
//! folder, `DITHERGL_EXPECT_UPDATE=1` rewrites the references), `{"frame": 40, "quit": true}`.
//! Results and errors are logged; failed expectations make the process exit with status 1.

use dither_kernel::{json, Value};
use eframe::egui;
use serde::Deserialize;

use crate::host::Host;

#[derive(Debug, Clone, Deserialize)]
pub struct Step {
    pub frame: u64,
    #[serde(default)]
    pub call: Option<String>,
    #[serde(default)]
    pub params: Value,
    #[serde(default)]
    pub screenshot: Option<String>,
    #[serde(default)]
    pub region: Option<String>,
    #[serde(default)]
    pub max_width: Option<u32>,
    #[serde(default)]
    pub expect: Option<String>,
    #[serde(default)]
    pub quit: bool,
}

static FAILURES: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// Failed `expect` steps so far (the native entry point turns this into the exit status).
pub fn failures() -> usize {
    FAILURES.load(std::sync::atomic::Ordering::Relaxed)
}

#[derive(Default)]
pub struct Script {
    steps: Vec<Step>,
    frame: u64,
}

impl Script {
    #[cfg(not(target_arch = "wasm32"))]
    pub fn from_env() -> Self {
        let Ok(path) = std::env::var("DITHERGL_SCRIPT") else { return Self::default() };
        match std::fs::read_to_string(&path)
            .map_err(|e| e.to_string())
            .and_then(|t| serde_json::from_str(&t).map_err(|e| e.to_string()))
        {
            Ok(steps) => Self { steps, frame: 0 },
            Err(e) => {
                log::error!("DITHERGL_SCRIPT {path}: {e}");
                Self::default()
            }
        }
    }

    #[cfg(target_arch = "wasm32")]
    pub fn from_env() -> Self {
        Self::default()
    }

    pub fn is_empty(&self) -> bool {
        self.steps.is_empty()
    }

    /// Steps due this frame (call after rendering, so screenshots see the frame just drawn).
    pub fn due(&mut self) -> Vec<Step> {
        self.frame += 1;
        let frame = self.frame;
        let (now, later): (Vec<Step>, Vec<Step>) = self.steps.drain(..).partition(|s| s.frame <= frame);
        self.steps = later;
        now
    }
}

pub fn run(host: &mut Host, ctx: &egui::Context, steps: Vec<Step>) {
    for step in steps {
        if let Some(method) = &step.call {
            match host.call(ctx, method, step.params.clone()) {
                Ok(v) => log::info!("script frame {}: {method} -> {}", step.frame, truncate(&v.to_string())),
                Err(e) => log::warn!("script frame {}: {method} failed: {e}", step.frame),
            }
        }
        if let Some(path) = &step.screenshot {
            let params = json!({"region": step.region.as_deref().unwrap_or("window"), "max_width": step.max_width.unwrap_or(8192)});
            match host.call(ctx, "screenshot", params) {
                Ok(v) => {
                    let bytes = crate::base64::decode(v["data"].as_str().unwrap_or_default()).unwrap_or_default();
                    #[cfg(not(target_arch = "wasm32"))]
                    match std::fs::write(path, bytes) {
                        Ok(()) => {
                            log::info!("script frame {}: screenshot {path} {}x{}", step.frame, v["width"], v["height"])
                        }
                        Err(e) => log::error!("script: write {path}: {e}"),
                    }
                    #[cfg(target_arch = "wasm32")]
                    let _ = (bytes, path);
                }
                Err(e) => log::error!("script frame {}: screenshot failed: {e}", step.frame),
            }
        }
        if let Some(reference) = &step.expect {
            let region = step.region.as_deref().unwrap_or("pixels");
            match expect(host, ctx, reference, region) {
                Ok(outcome) => log::info!("expect {reference}: {outcome}"),
                Err(e) => {
                    FAILURES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    log::error!("expect {reference}: {e}");
                }
            }
        }
        if step.quit {
            log::info!("script frame {}: quit", step.frame);
            let _ = host.call(ctx, "quit", json!({}));
        }
    }
}

/// Compares the frame region with a reference PNG, pixel for pixel. On a mismatch the
/// actual frame is saved next to the system temp dir for inspection.
#[cfg(target_arch = "wasm32")]
fn expect(_host: &mut Host, _ctx: &egui::Context, reference: &str, _region: &str) -> Result<&'static str, String> {
    Err(format!("{reference}: reference images need a filesystem"))
}

#[cfg(not(target_arch = "wasm32"))]
fn expect(host: &mut Host, ctx: &egui::Context, reference: &str, region: &str) -> Result<&'static str, String> {
    let shot = host.call(ctx, "screenshot", json!({"region": region, "max_width": 8192})).map_err(|e| e.to_string())?;
    let png = crate::base64::decode(shot["data"].as_str().unwrap_or_default())?;
    let actual = image::load_from_memory(&png).map_err(|e| e.to_string())?.to_rgb8();
    // DITHERGL_EXPECT_DIR swaps the reference folder (one set of references per renderer:
    // Apple GPU vs. Mesa llvmpipe in CI); DITHERGL_EXPECT_UPDATE=1 writes the frames as the
    // new references instead of comparing.
    let reference = match std::env::var("DITHERGL_EXPECT_DIR") {
        Ok(dir) if !dir.is_empty() => {
            let name = std::path::Path::new(reference).file_name().unwrap_or_default();
            std::path::Path::new(&dir).join(name).to_string_lossy().into_owned()
        }
        _ => reference.to_owned(),
    };
    let reference = reference.as_str();
    if std::env::var("DITHERGL_EXPECT_UPDATE").is_ok_and(|v| v == "1") {
        if let Some(dir) = std::path::Path::new(reference).parent() {
            std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        }
        actual.save(reference).map_err(|e| format!("{reference}: {e}"))?;
        return Ok("reference written");
    }
    let wanted = image::open(reference).map_err(|e| format!("{reference}: {e}"))?.to_rgb8();
    if actual.dimensions() != wanted.dimensions() {
        return Err(format!("size {:?}, reference {:?}", actual.dimensions(), wanted.dimensions()));
    }
    let (mut differ, mut max) = (0usize, 0u8);
    for (a, b) in actual.pixels().zip(wanted.pixels()) {
        let d = a.0.iter().zip(b.0.iter()).map(|(x, y)| x.abs_diff(*y)).max().unwrap_or(0);
        if d > 0 {
            differ += 1;
            max = max.max(d);
        }
    }
    if differ == 0 {
        return Ok("identical");
    }
    let dir = std::env::temp_dir().join("dithergl-parity");
    let _ = std::fs::create_dir_all(&dir);
    let name = std::path::Path::new(reference).file_name().map(|n| n.to_owned()).unwrap_or_default();
    let _ = actual.save(dir.join(name));
    Err(format!("{differ} of {} pixels differ (max {max}); actual frame saved under the temp dir", actual.len() / 3))
}

fn truncate(s: &str) -> String {
    if s.len() > 300 {
        format!("{}…", &s[..s.char_indices().nth(300).map_or(s.len(), |(i, _)| i)])
    } else {
        s.to_owned()
    }
}
