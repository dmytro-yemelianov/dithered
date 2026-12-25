//! `palette` service: palette mode, famous / colour-grade / adaptive palettes (Python `PaletteManager`).

use std::sync::Arc;

use dither_core::palettes::{self, Rgb, Selection, ADAPTIVE, PALETTE_MODES};
use dither_core::rng::Rng;
use dither_kernel::{json, Attachment, CommandSpec, Context, Error, Event, Service, Value};

use super::assets::SourceImage;
use super::video::VideoService;

/// Result of an adaptive-palette job.
struct AdaptiveResult(Vec<Rgb>);

pub struct PaletteService {
    pub selection: Selection,
    /// Last computed adaptive palette (k colours, unpadded).
    pub adaptive: Vec<Rgb>,
    pub computing: bool,
    source: Option<Arc<SourceImage>>,
    /// Switch to Adaptive mode when the running job finishes.
    activate_when_done: bool,
    /// Number of the latest job; the results of older ones are dropped.
    job: u64,
    seed: u64,
}

impl Default for PaletteService {
    fn default() -> Self {
        Self {
            selection: Selection::default(),
            adaptive: Vec::new(),
            computing: false,
            source: None,
            activate_when_done: false,
            job: 0,
            seed: Rng::from_entropy().next_u64(),
        }
    }
}

impl PaletteService {
    /// The 16 colours the shader uses now.
    pub fn colors(&self) -> Vec<Rgb> {
        if self.selection.mode == ADAPTIVE && self.adaptive.is_empty() {
            return palettes::pad16(vec![[0.0; 3]]); // Python's placeholder before the first calculation
        }
        self.selection.colors(&self.adaptive)
    }

    fn changed(&self, cx: &mut Context<'_>) {
        cx.publish("palette.changed", json!({"mode": self.selection.mode, "label": self.selection.label()}));
    }

    /// Starts k-means on the image shown: the still, or the current frame of a video. Returns
    /// false if there is none (a shader, or a video before its first frame).
    fn compute(&mut self, cx: &mut Context<'_>, activate: bool) -> bool {
        let video = cx.query::<VideoService>().filter(|v| v.is_active());
        let src = video.map_or_else(|| self.source.clone(), VideoService::current_image);
        let Some(src) = src else { return false };
        let k = self.selection.adaptive_colors as usize;
        self.computing = true;
        self.activate_when_done |= activate;
        self.seed = self.seed.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let seed = self.seed;
        self.job += 1;
        let job = self.job;
        cx.spawn("palette.adaptive_done", move || {
            let mut rng = Rng::new(seed);
            let colors = palettes::adaptive_palette(&src.rgb, src.width, src.height, k, &mut rng);
            Ok((
                json!({"job": job, "k": k, "count": colors.len()}),
                Some(Arc::new(AdaptiveResult(colors)) as Attachment),
            ))
        });
        true
    }

    fn state(&self) -> Value {
        json!({
            "selection": self.selection,
            "label": self.selection.label(),
            "palette_modes": PALETTE_MODES,
            "colors": self.colors(),
            "adaptive_computed": !self.adaptive.is_empty(),
            "computing": self.computing,
            "famous": palettes::famous().iter().map(|p| &p.name).collect::<Vec<_>>(),
            "color_grade_bases": palettes::grade_bases().iter().map(|b| &b.name).collect::<Vec<_>>(),
            "bitness_values": palettes::bitness_values(),
            "adaptive_sizes": palettes::adaptive_sizes(),
        })
    }
}

impl Service for PaletteService {
    fn name(&self) -> &'static str {
        "palette"
    }

    fn commands(&self) -> Vec<CommandSpec> {
        vec![
            CommandSpec::new("palette_state", "Palette mode, the active 16 colours and the available palettes.")
                .read_only(),
            CommandSpec::new("set_palette_mode", "Select the palette mode by index (names in get_state).")
                .arg("mode", json!({"type": "integer", "minimum": 0})),
            CommandSpec::new("cycle_palette_mode", "Next palette mode; entering Adaptive computes it if needed."),
            CommandSpec::new(
                "calculate_adaptive_palette",
                "Extract a palette from the current image and switch to it (same as Shift+P).",
            ),
            CommandSpec::new("set_famous_palette", "Pick a famous palette by index (switches to Famous mode).")
                .arg("index", json!({"type": "integer", "minimum": 0})),
            CommandSpec::new(
                "set_color_grade",
                "Colour-grade base colour index and/or bit depth (switches to Color-grade mode).",
            )
            .param("base", json!({"type": "integer", "minimum": 0}))
            .param("bits", json!({"type": "integer", "enum": [1, 2, 4, 8]})),
            CommandSpec::new("set_adaptive_colors", "Number of colours the adaptive palette extracts.")
                .arg("count", json!({"type": "integer", "enum": [1, 2, 4, 8, 16, 32, 64]})),
            CommandSpec::new("set_palette_selection", "Replace the whole palette selection (used by presets).")
                .arg("selection", json!({"type": "object"})),
        ]
    }

    fn handle(&mut self, cx: &mut Context<'_>, method: &str, p: Value) -> Result<Value, Error> {
        match method {
            "palette_state" => return Ok(self.state()),
            "set_palette_mode" => {
                let mode = p["mode"].as_u64().unwrap_or(0) as usize;
                if mode >= PALETTE_MODES.len() {
                    return Err(Error::invalid(format!("mode must be < {}", PALETTE_MODES.len()))
                        .with_data(json!({"palette_modes": PALETTE_MODES})));
                }
                self.selection.mode = mode;
                if mode == ADAPTIVE && self.adaptive.is_empty() {
                    self.compute(cx, false);
                }
            }
            "cycle_palette_mode" => {
                self.selection.mode = (self.selection.mode + 1) % PALETTE_MODES.len();
                if self.selection.mode == ADAPTIVE && self.adaptive.is_empty() {
                    self.compute(cx, false);
                }
            }
            "calculate_adaptive_palette" => {
                if !self.compute(cx, true) {
                    return Err(Error::failed("No image loaded to extract a palette from"));
                }
                return Ok(json!({"computing": true}));
            }
            "set_famous_palette" => {
                let i = p["index"].as_u64().unwrap_or(0) as usize;
                if i >= palettes::famous().len() {
                    return Err(Error::invalid(format!("index must be < {}", palettes::famous().len())));
                }
                self.selection.famous_index = i;
                self.selection.mode = palettes::FAMOUS;
            }
            "set_color_grade" => {
                if let Some(b) = p["base"].as_u64() {
                    if b as usize >= palettes::grade_bases().len() {
                        return Err(Error::invalid(format!("base must be < {}", palettes::grade_bases().len())));
                    }
                    self.selection.grade_base = b as usize;
                }
                if let Some(bits) = p["bits"].as_u64() {
                    self.selection.grade_bits = bits as u32;
                }
                self.selection.mode = palettes::COLOR_GRADE;
            }
            "set_adaptive_colors" => {
                self.selection.adaptive_colors = p["count"].as_u64().unwrap_or(16) as u32;
                if self.selection.mode == ADAPTIVE {
                    self.compute(cx, false);
                }
            }
            "set_palette_selection" => {
                let sel: Selection =
                    serde_json::from_value(p["selection"].clone()).map_err(|e| Error::invalid(e.to_string()))?;
                let recompute = sel.mode == ADAPTIVE
                    && (self.adaptive.is_empty() || sel.adaptive_colors != self.selection.adaptive_colors);
                self.selection = sel;
                if recompute {
                    self.compute(cx, false);
                }
            }
            _ => return Err(Error::not_found(method.to_owned())),
        }
        self.changed(cx);
        Ok(Value::Null)
    }

    fn subscriptions(&self) -> Vec<&'static str> {
        vec!["source.loaded", "shader.loaded"]
    }

    fn on_event(&mut self, cx: &mut Context<'_>, event: &Event) {
        match event.topic.as_str() {
            "source.loaded" => self.source = event.get::<SourceImage>(),
            "shader.loaded" => self.source = None,
            "palette.adaptive_done" => {
                // A failed job (it panicked) carries no number.
                if event.error.is_none() && event.data["job"].as_u64() != Some(self.job) {
                    return; // superseded by a later one
                }
                self.computing = false;
                if let Some(err) = &event.error {
                    cx.publish(
                        "notice",
                        json!({"level": "error", "text": format!("Adaptive palette failed: {}", err.message)}),
                    );
                    return;
                }
                if let Some(result) = event.get::<AdaptiveResult>() {
                    self.adaptive = result.0.clone();
                    if std::mem::take(&mut self.activate_when_done) {
                        self.selection.mode = ADAPTIVE;
                    }
                    self.changed(cx);
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use dither_kernel::Kernel;

    use super::*;

    fn noise(w: u32, h: u32) -> Arc<SourceImage> {
        let mut rng = Rng::new(1);
        Arc::new(SourceImage { width: w, height: h, rgb: (0..w * h * 3).map(|_| rng.below(256) as u8).collect() })
    }

    /// Pumps until `done`, then long enough for any other job to report.
    fn settle(k: &mut Kernel, done: impl Fn(&PaletteService) -> bool) {
        for i in 0..2000 {
            k.pump(i as f64 * 0.01);
            if done(k.service::<PaletteService>().unwrap()) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        std::thread::sleep(std::time::Duration::from_millis(1500));
        k.pump(100.0);
    }

    #[test]
    fn a_slow_older_palette_does_not_replace_a_newer_one() {
        let mut k = Kernel::new();
        k.register(PaletteService::default());
        k.publish_with("source.loaded", json!({}), noise(100, 100) as Attachment);
        k.call("set_adaptive_colors", json!({"count": 64})).unwrap();
        k.call("calculate_adaptive_palette", json!({})).unwrap(); // slow
        k.call("set_adaptive_colors", json!({"count": 1})).unwrap();
        k.call("calculate_adaptive_palette", json!({})).unwrap(); // done at once
        settle(&mut k, |p| p.adaptive.len() == 1);
        let p = k.service::<PaletteService>().unwrap();
        assert_eq!((p.adaptive.len(), p.computing, p.selection.mode), (1, false, ADAPTIVE));
    }

    fn solid(v: u8) -> Arc<SourceImage> {
        Arc::new(SourceImage { width: 2, height: 2, rgb: vec![v; 12] })
    }

    #[test]
    fn the_palette_comes_from_the_video_frame_on_screen() {
        let mut k = Kernel::new();
        k.register(PaletteService::default()).register(VideoService::showing(solid(255)));
        k.service_mut::<PaletteService>().unwrap().source = Some(solid(0)); // the still shown before
        k.call("calculate_adaptive_palette", json!({})).unwrap();
        settle(&mut k, |p| !p.adaptive.is_empty());
        assert_eq!(k.service::<PaletteService>().unwrap().adaptive, [[1.0; 3]]);
    }

    #[test]
    fn a_shader_has_no_image_to_take_a_palette_from() {
        let mut k = Kernel::new();
        k.register(PaletteService::default());
        k.publish_with("source.loaded", json!({}), solid(0) as Attachment);
        k.publish("shader.loaded", json!({}));
        k.pump(0.0);
        assert!(k.call("calculate_adaptive_palette", json!({})).unwrap_err().message.contains("No image"));
    }
}
