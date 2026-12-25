//! `state` service: view, dithering and effect parameters (Python `StateManager` + `EffectsManager`).

use dither_core::effects::{EffectsState, PIXEL_SEPARATION_MODES, SCANLINES_MODES};
use dither_core::rng::Rng;
use dither_core::{RenderParams, DITHER_MODES};
use dither_kernel::{json, CommandSpec, Context, Error, Event, Service, Value};
use serde::Serialize;

pub const MIN_ZOOM: f32 = 0.1;
/// The limits the Python app actually enforced (its config said 0.1–10 but was never read).
pub const MAX_ZOOM: f32 = 50.0;
pub const MIN_PIXELS: u32 = 8;
pub const MAX_PIXELS: u32 = 4096;
pub const MAX_SCALE: u32 = 16;
/// Index of the "Pattern-based" dither mode.
pub const PATTERN_MODE: i32 = 8;
/// Pattern names (Python's fallback list; `patternLibrary.json` never existed in the repo).
pub const PATTERN_NAMES: [&str; 5] =
    ["Оберегова смуга", "Шахматка Поділля", "Козацький хрестик", "Чорнобривцева стрічка", "Подільська хвилька"];

/// Canvas and view settings.
#[derive(Debug, Clone, Serialize)]
pub struct View {
    pub pixel_width: u32,
    pub pixel_height: u32,
    pub scale: u32,
    pub dither_mode: i32,
    pub pattern_id: i32,
    /// Error-diffusion modes: boustrophedon scan, and the share of the error passed on (0..1).
    pub serpentine: bool,
    pub diffusion_strength: f32,
    /// Current zoom and pan, eased every frame toward the targets.
    pub zoom: f32,
    pub pan: [f32; 2],
    pub target_zoom: f32,
    pub target_pan: [f32; 2],
    /// Per-second easing rate: `f = min(1, easing_speed * dt)`.
    pub easing_speed: f32,
    pub ui_visible: bool,
    pub show_quote: bool,
    pub fullscreen: bool,
    /// Width / height of the current source image.
    pub image_aspect: f32,
}

impl Default for View {
    fn default() -> Self {
        Self {
            pixel_width: 192,
            pixel_height: 256,
            scale: 4,
            dither_mode: 0,
            pattern_id: 0,
            serpentine: true,
            diffusion_strength: 1.0,
            zoom: 1.0,
            pan: [0.0, 0.0],
            target_zoom: 1.0,
            target_pan: [0.0, 0.0],
            easing_speed: 8.0,
            ui_visible: true,
            show_quote: true,
            fullscreen: false,
            image_aspect: 1.0,
        }
    }
}

pub struct StateService {
    pub view: View,
    pub effects: EffectsState,
    rng: Rng,
    last_tick: Option<f64>,
}

impl StateService {
    pub fn new(view: View) -> Self {
        Self { view, effects: EffectsState::default(), rng: Rng::from_entropy(), last_tick: None }
    }

    pub fn render_params(&self) -> RenderParams {
        RenderParams {
            dither_mode: self.view.dither_mode,
            pattern_id: self.view.pattern_id,
            zoom: self.view.zoom,
            pan: self.view.pan,
            image_aspect: self.view.image_aspect,
            show_quote: self.view.show_quote,
            serpentine: self.view.serpentine,
            diffusion_strength: self.view.diffusion_strength,
        }
    }

    fn changed(&self, cx: &mut Context<'_>, what: &str) {
        cx.publish("state.changed", json!({"what": what}));
    }

    fn resized(&self, cx: &mut Context<'_>) {
        let v = &self.view;
        cx.publish(
            "state.canvas_resized",
            json!({"pixel_width": v.pixel_width, "pixel_height": v.pixel_height, "scale": v.scale}),
        );
        self.changed(cx, "canvas");
    }

    fn set_target_zoom(&mut self, zoom: f32) {
        self.view.target_zoom = zoom.clamp(MIN_ZOOM, MAX_ZOOM);
    }
}

fn int(p: &Value, k: &str) -> i64 {
    p[k].as_i64().unwrap_or_default()
}

fn num(p: &Value, k: &str) -> f64 {
    p[k].as_f64().unwrap_or_default()
}

impl Service for StateService {
    fn name(&self) -> &'static str {
        "state"
    }

    fn commands(&self) -> Vec<CommandSpec> {
        let effect = json!({"type": "string"});
        vec![
            CommandSpec::new("view_state", "Canvas size, scale, dither mode, zoom/pan, UI flags and every effect parameter.").read_only(),
            CommandSpec::new("list_effects", "Every effect with its enabled flag and strength (if it has one).").read_only(),
            CommandSpec::new(
                "set_effect",
                "Enable or disable an effect and optionally set its strength. Most screen effects only show while 'old_screen' (the master toggle) is enabled.",
            )
            .arg("name", effect.clone())
            .arg("enabled", json!({"type": "boolean"}))
            .param("strength", json!({"type": "number", "minimum": 0})),
            CommandSpec::new("toggle_effect", "Flip an effect on or off.").arg("name", effect),
            CommandSpec::new("set_effect_params", "Set raw effect parameters by field name (e.g. scanlines_mode, matrix_spacing).")
                .arg("values", json!({"type": "object"})),
            CommandSpec::new("cycle_scanlines", "Cycle scanlines: Off, Light, Intensive."),
            CommandSpec::new("cycle_pixel_separation", "Cycle pixel separation modes."),
            CommandSpec::new("reset_effects", "Turn every effect off and restore default strengths."),
            CommandSpec::new(
                "set_dither_mode",
                "Select the dithering algorithm by index, 0-16 (names in get_state). 10 and up are error diffusion (options: set_diffusion).",
            )
            .arg("mode", json!({"type": "integer", "minimum": 0})),
            CommandSpec::new("cycle_dither_mode", "Next (or previous) dithering algorithm.")
                .param("step", json!({"type": "integer", "default": 1})),
            CommandSpec::new("cycle_pattern", "Next/previous pattern of the Pattern-based dither mode (only while that mode is active).")
                .param("step", json!({"type": "integer", "default": 1})),
            CommandSpec::new("set_pattern", "Pattern used by the Pattern-based dither mode.")
                .arg("id", json!({"type": "integer", "minimum": 0, "maximum": 4})),
            CommandSpec::new(
                "set_diffusion",
                "Options of the error-diffusion dither modes (10 and up): serpentine scanning (every other row right to left) and strength, the share of each pixel's error passed on (0 = nearest colour, 1 = full diffusion). Omitted options keep their values.",
            )
            .param("serpentine", json!({"type": "boolean"}))
            .param("strength", json!({"type": "number", "minimum": 0, "maximum": 1})),
            CommandSpec::new("set_pixel_size", "Set the dither canvas resolution in pixels.")
                .arg("width", json!({"type": "integer", "minimum": MIN_PIXELS, "maximum": MAX_PIXELS}))
                .arg("height", json!({"type": "integer", "minimum": MIN_PIXELS, "maximum": MAX_PIXELS})),
            CommandSpec::new("set_scale", "Set how many screen pixels each canvas pixel covers (resizes the window).")
                .arg("scale", json!({"type": "integer", "minimum": 1, "maximum": MAX_SCALE})),
            CommandSpec::new("zoom", "Multiply the zoom by a factor (eased). Zoom above 1 shows the image smaller.")
                .arg("factor", json!({"type": "number", "minimum": 0.01, "maximum": 100})),
            CommandSpec::new("set_zoom", "Set the zoom level (eased). Zoom above 1 shows the image smaller.")
                .arg("zoom", json!({"type": "number", "minimum": MIN_ZOOM, "maximum": MAX_ZOOM})),
            CommandSpec::new("pan", "Move the view by a fraction of the image (eased). Positive dx moves the content left, positive dy down.")
                .arg("dx", json!({"type": "number"}))
                .arg("dy", json!({"type": "number"})),
            CommandSpec::new("set_pan", "Set the pan target (eased).")
                .arg("x", json!({"type": "number"}))
                .arg("y", json!({"type": "number"})),
            CommandSpec::new("set_easing", "How fast zoom and pan follow their targets (per second).")
                .arg("speed", json!({"type": "number", "minimum": 0.1, "maximum": 100})),
            CommandSpec::new("reset_view", "Reset zoom and pan."),
            CommandSpec::new("set_ui_visible", "Show or hide the interface.").arg("visible", json!({"type": "boolean"})),
            CommandSpec::new("toggle_ui", "Show or hide the interface."),
            CommandSpec::new("set_show_quote", "Show or hide the quote strip.").arg("visible", json!({"type": "boolean"})),
            CommandSpec::new("toggle_fullscreen", "Toggle fullscreen."),
        ]
    }

    fn handle(&mut self, cx: &mut Context<'_>, method: &str, p: Value) -> Result<Value, Error> {
        match method {
            "view_state" => Ok(json!({
                "view": self.view,
                "effects": self.effects,
                "dither_modes": DITHER_MODES,
                "scanlines_modes": SCANLINES_MODES,
                "pixel_separation_modes": PIXEL_SEPARATION_MODES,
                "pattern_names": PATTERN_NAMES,
            })),
            "list_effects" => Ok(Value::Array(
                EffectsState::effect_names()
                    .into_iter()
                    .map(|n| {
                        let strength = EffectsState::strength_field(&n).and_then(|f| self.effects.get(&f));
                        json!({"name": n, "enabled": self.effects.is_enabled(&n), "strength": strength})
                    })
                    .collect(),
            )),
            "set_effect" => {
                let name = p["name"].as_str().unwrap_or_default();
                let names = EffectsState::effect_names();
                if !names.iter().any(|n| n == name) {
                    return Err(
                        Error::invalid(format!("Unknown effect '{name}'")).with_data(json!({"available": names}))
                    );
                }
                let strength_field = EffectsState::strength_field(name);
                if p.get("strength").is_some() && strength_field.is_none() {
                    return Err(Error::invalid(format!("Effect '{name}' has no strength")));
                }
                self.effects.set(&format!("{name}_enabled"), p["enabled"].clone());
                if let (Some(s), Some(field)) = (p.get("strength"), strength_field) {
                    self.effects.set(&field, s.clone());
                }
                self.changed(cx, "effects");
                Ok(Value::Null)
            }
            "toggle_effect" => {
                let name = p["name"].as_str().unwrap_or_default();
                let now = self.effects.toggle(name).ok_or_else(|| {
                    Error::invalid(format!("Unknown effect '{name}'"))
                        .with_data(json!({"available": EffectsState::effect_names()}))
                })?;
                self.changed(cx, "effects");
                Ok(json!(now))
            }
            "set_effect_params" => {
                let values = p["values"].as_object().cloned().unwrap_or_default();
                let rejected = self.effects.apply(&values);
                self.changed(cx, "effects");
                let mut problems = Vec::new();
                if !rejected.unknown.is_empty() {
                    problems.push(format!("Unknown effect parameter(s): {}", rejected.unknown.join(", ")));
                }
                if !rejected.invalid.is_empty() {
                    problems.push(format!("Wrong value for effect parameter(s): {}", rejected.invalid.join(", ")));
                }
                if problems.is_empty() {
                    Ok(Value::Null)
                } else {
                    Err(Error::invalid(format!("{}. The others were applied.", problems.join("; "))))
                }
            }
            "cycle_scanlines" => {
                let name = self.effects.cycle_scanlines();
                self.changed(cx, "effects");
                Ok(json!(name))
            }
            "cycle_pixel_separation" => {
                let name = self.effects.cycle_pixel_separation();
                self.changed(cx, "effects");
                Ok(json!(name))
            }
            "reset_effects" => {
                self.effects = EffectsState::default();
                self.changed(cx, "effects");
                Ok(Value::Null)
            }
            "set_dither_mode" => {
                let mode = int(&p, "mode");
                if mode as usize >= DITHER_MODES.len() {
                    return Err(Error::invalid(format!("mode must be < {}", DITHER_MODES.len()))
                        .with_data(json!({"dither_modes": DITHER_MODES})));
                }
                self.view.dither_mode = mode as i32;
                self.changed(cx, "dither");
                Ok(json!(DITHER_MODES[mode as usize]))
            }
            "cycle_dither_mode" => {
                let n = DITHER_MODES.len() as i64;
                self.view.dither_mode = (self.view.dither_mode as i64 + int(&p, "step")).rem_euclid(n) as i32;
                self.changed(cx, "dither");
                Ok(json!(DITHER_MODES[self.view.dither_mode as usize]))
            }
            "cycle_pattern" => {
                if self.view.dither_mode != PATTERN_MODE {
                    return Err(Error::failed(
                        "Pattern navigation works in the Pattern-based dither mode (SPACE to cycle modes)",
                    ));
                }
                let n = PATTERN_NAMES.len() as i64;
                self.view.pattern_id = (self.view.pattern_id as i64 + int(&p, "step")).rem_euclid(n) as i32;
                self.changed(cx, "dither");
                Ok(json!(PATTERN_NAMES[self.view.pattern_id as usize]))
            }
            "set_pattern" => {
                self.view.pattern_id = int(&p, "id") as i32;
                self.changed(cx, "dither");
                Ok(Value::Null)
            }
            "set_diffusion" => {
                if let Some(on) = p["serpentine"].as_bool() {
                    self.view.serpentine = on;
                }
                if let Some(strength) = p["strength"].as_f64() {
                    self.view.diffusion_strength = strength as f32;
                }
                self.changed(cx, "dither");
                Ok(json!({"serpentine": self.view.serpentine, "strength": self.view.diffusion_strength}))
            }
            "set_pixel_size" => {
                let (w, h) = (int(&p, "width") as u32, int(&p, "height") as u32);
                if (w, h) != (self.view.pixel_width, self.view.pixel_height) {
                    self.view.pixel_width = w;
                    self.view.pixel_height = h;
                    self.resized(cx);
                }
                Ok(Value::Null)
            }
            "set_scale" => {
                let s = int(&p, "scale") as u32;
                if s != self.view.scale {
                    self.view.scale = s;
                    self.resized(cx);
                }
                Ok(Value::Null)
            }
            "zoom" => {
                self.set_target_zoom(self.view.target_zoom * num(&p, "factor") as f32);
                Ok(json!(self.view.target_zoom))
            }
            "set_zoom" => {
                self.set_target_zoom(num(&p, "zoom") as f32);
                Ok(json!(self.view.target_zoom))
            }
            "pan" => {
                self.view.target_pan[0] += num(&p, "dx") as f32;
                self.view.target_pan[1] += num(&p, "dy") as f32;
                Ok(json!(self.view.target_pan))
            }
            "set_pan" => {
                self.view.target_pan = [num(&p, "x") as f32, num(&p, "y") as f32];
                Ok(json!(self.view.target_pan))
            }
            "set_easing" => {
                self.view.easing_speed = num(&p, "speed") as f32;
                Ok(Value::Null)
            }
            "reset_view" => {
                self.view.target_zoom = 1.0;
                self.view.target_pan = [0.0, 0.0];
                Ok(Value::Null)
            }
            "set_ui_visible" | "toggle_ui" => {
                self.view.ui_visible =
                    if method == "toggle_ui" { !self.view.ui_visible } else { p["visible"].as_bool().unwrap_or(true) };
                self.changed(cx, "ui");
                Ok(json!(self.view.ui_visible))
            }
            "set_show_quote" => {
                self.view.show_quote = p["visible"].as_bool().unwrap_or(true);
                self.changed(cx, "quote");
                Ok(Value::Null)
            }
            "toggle_fullscreen" => {
                self.view.fullscreen = !self.view.fullscreen;
                cx.publish("window.fullscreen", json!({"fullscreen": self.view.fullscreen}));
                Ok(json!(self.view.fullscreen))
            }
            _ => Err(Error::not_found(method.to_owned())),
        }
    }

    fn subscriptions(&self) -> Vec<&'static str> {
        vec!["source.loaded", "source.frame", "video.opened"]
    }

    fn on_event(&mut self, cx: &mut Context<'_>, event: &Event) {
        // Stills, video frames and newly opened videos all carry the source aspect.
        if let Some(aspect) = event.data["aspect"].as_f64().filter(|a| *a > 0.0) {
            if (aspect as f32 - self.view.image_aspect).abs() > f32::EPSILON {
                self.view.image_aspect = aspect as f32;
                self.changed(cx, "source");
            }
        }
    }

    fn tick(&mut self, cx: &mut Context<'_>) {
        let now = cx.now();
        let dt = self.last_tick.map_or(0.0, |t| (now - t).max(0.0));
        self.last_tick = Some(now);
        self.effects.update_tape(now, dt, &mut self.rng);
        let v = &mut self.view;
        let f = (v.easing_speed.max(0.1) * dt as f32).min(1.0);
        v.zoom += (v.target_zoom - v.zoom) * f;
        v.pan[0] += (v.target_pan[0] - v.pan[0]) * f;
        v.pan[1] += (v.target_pan[1] - v.pan[1]) * f;
        let moving = (v.target_zoom - v.zoom).abs() > 1e-5
            || (v.target_pan[0] - v.pan[0]).abs() > 1e-6
            || (v.target_pan[1] - v.pan[1]).abs() > 1e-6;
        if moving {
            cx.wake();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dither_kernel::Kernel;

    fn kernel() -> (Kernel, std::sync::mpsc::Receiver<Event>) {
        let mut k = Kernel::new();
        k.register(StateService::new(View::default()));
        let rx = k.listen("state.changed");
        (k, rx)
    }

    fn view(k: &Kernel) -> View {
        k.service::<StateService>().map(|s| s.view.clone()).unwrap_or_default()
    }

    #[test]
    fn error_diffusion_modes_are_selectable() {
        let (mut k, _rx) = kernel();
        assert_eq!(k.call("set_dither_mode", json!({"mode": 10})).unwrap(), json!("Floyd-Steinberg (error diffusion)"));
        assert_eq!(
            k.call("set_dither_mode", json!({"mode": 16})).unwrap(),
            json!("Jarvis-Judice-Ninke (error diffusion)")
        );
        let err = k.call("set_dither_mode", json!({"mode": 17})).unwrap_err();
        assert_eq!(err.message, "mode must be < 17");
        assert_eq!(k.call("cycle_dither_mode", json!({})).unwrap(), json!("Floyd-Steinberg (noise)"));
        let p = k.service::<StateService>().unwrap().render_params();
        assert_eq!(p.dither_mode, 0);
        assert!(p.diffusion_kernel().is_none());
    }

    #[test]
    fn set_diffusion_validates_and_applies() {
        let (mut k, rx) = kernel();
        let v = view(&k);
        assert!(v.serpentine);
        assert_eq!(v.diffusion_strength, 1.0);

        for bad in [
            json!({"strength": 1.5}),
            json!({"strength": -0.1}),
            json!({"strength": "half"}),
            json!({"serpentine": "yes"}),
            json!({"amount": 0.5}),
        ] {
            let err = k.call("set_diffusion", bad.clone()).unwrap_err();
            assert_eq!(err.code, dither_kernel::Error::invalid("").code, "{bad}: {err}");
        }
        assert_eq!(view(&k).diffusion_strength, 1.0);

        let reply = k.call("set_diffusion", json!({"strength": 0.25})).unwrap();
        assert_eq!(reply, json!({"serpentine": true, "strength": 0.25}));
        let reply = k.call("set_diffusion", json!({"serpentine": false})).unwrap();
        assert_eq!(reply, json!({"serpentine": false, "strength": 0.25}));
        // No options: only reports.
        assert_eq!(k.call("set_diffusion", json!({})).unwrap(), reply);

        k.call("set_dither_mode", json!({"mode": 13})).unwrap();
        let p = k.service::<StateService>().unwrap().render_params();
        assert_eq!(p.diffusion_kernel().map(|k| k.name), Some("Sierra"));
        assert_eq!(p.diffusion_options(), dither_core::diffusion::Options { serpentine: false, strength: 0.25 });

        k.pump(0.0);
        let whats: Vec<Value> = rx.try_iter().map(|e| e.data["what"].clone()).collect();
        assert!(whats.iter().filter(|w| *w == "dither").count() >= 3, "{whats:?}");
    }

    #[test]
    fn set_effect_params_names_the_bad_values() {
        let (mut k, _rx) = kernel();
        let values = json!({"values": {"vignette_enabled": true, "scanlines_mode": "Light", "nope": 1}});
        let err = k.call("set_effect_params", values).unwrap_err();
        assert_eq!(err.code, Error::INVALID_PARAMS);
        assert!(err.message.contains("scanlines_mode") && err.message.contains("nope"), "{}", err.message);
        assert!(k.service::<StateService>().unwrap().effects.vignette_enabled, "the good value is applied");
    }

    #[test]
    fn set_effect_makes_scanlines_visible() {
        let (mut k, _rx) = kernel();
        k.call("set_effect", json!({"name": "scanlines", "enabled": true})).unwrap();
        assert_eq!(k.service::<StateService>().unwrap().effects.scanlines_mode, 1);
        k.call("toggle_effect", json!({"name": "pixel_separation"})).unwrap();
        assert_eq!(k.service::<StateService>().unwrap().effects.pixel_separation_mode, 1);
    }
}
