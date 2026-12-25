//! Screen effects state (port of `EffectsState`/`EffectsManager` in `managers/effects_manager.py`).

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::rng::Rng;

pub const SCANLINES_MODES: [&str; 3] = ["Off", "Light", "Intensive"];
pub const PIXEL_SEPARATION_MODES: [&str; 7] =
    ["Off", "LCD Grid", "CRT Dots", "Retro Square", "Tetris Matrix", "LED Matrix", "Gameboy Matrix"];

/// Every screen effect parameter the old-screen shader reads, plus the animated tape values.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct EffectsState {
    pub old_screen_enabled: bool,

    pub scanlines_enabled: bool,
    pub scanlines_mode: i32,
    pub scanline_intensity: f32,

    pub pixel_separation_enabled: bool,
    pub pixel_separation_mode: i32,
    pub pixel_separation_strength: f32,

    pub matrix_spacing: f32,
    pub matrix_background_color: [f32; 3],
    pub matrix_inner_square_enabled: bool,
    pub matrix_inner_square_size: f32,

    pub pillow_enabled: bool,
    pub pillow_strength: f32,
    pub vignette_enabled: bool,
    pub vignette_strength: f32,
    pub glass_enabled: bool,
    pub glass_strength: f32,
    pub noise_enabled: bool,
    pub noise_strength: f32,
    pub analog_enabled: bool,
    pub analog_strength: f32,
    pub afterglow_enabled: bool,
    pub afterglow_strength: f32,
    pub wiggling_enabled: bool,
    pub wiggling_strength: f32,
    pub chromatic_aberration_enabled: bool,
    pub chromatic_aberration_strength: f32,
    pub screen_flicker_enabled: bool,
    pub screen_flicker_strength: f32,
    pub rolling_bars_enabled: bool,
    pub rolling_bars_strength: f32,
    pub frame_ghosting_enabled: bool,
    pub frame_ghosting_strength: f32,
    pub vhs_tracking_enabled: bool,
    pub vhs_tracking_strength: f32,
    pub rf_interference_enabled: bool,
    pub rf_interference_strength: f32,
    pub dropout_lines_enabled: bool,
    pub dropout_lines_strength: f32,
    pub color_bleeding_enabled: bool,
    pub color_bleeding_strength: f32,
    pub bloom_glow_enabled: bool,
    pub bloom_glow_strength: f32,

    pub tape_desync_enabled: bool,
    pub tape_desync_strength: f32,
    pub tape_desync_offset: f32,
    pub tape_desync_speed: f32,
    pub horizontal_sync_loss_enabled: bool,
    pub horizontal_sync_loss_strength: f32,
    pub horizontal_sync_loss_frequency: f32,
    pub horizontal_sync_loss_offset: f32,
    pub tape_speed_variation_enabled: bool,
    pub tape_speed_variation_strength: f32,
    pub tape_speed_variation_rate: f32,
    pub tracking_lines_enabled: bool,
    pub tracking_lines_strength: f32,
    pub tracking_lines_position: f32,
    pub chroma_shift_enabled: bool,
    pub chroma_shift_strength: f32,
    pub chroma_shift_horizontal: f32,
    pub chroma_shift_vertical: f32,
    pub head_clogging_enabled: bool,
    pub head_clogging_strength: f32,
    pub head_clogging_bands: i32,

    pub screen_burnin_enabled: bool,
    pub screen_burnin_strength: f32,
    pub interlacing_enabled: bool,
    pub interlacing_strength: f32,

    // Animation bookkeeping (not uniforms)
    #[serde(skip)]
    pub tape_speed_factor: f32,
    #[serde(skip)]
    pub head_clog_timer: f32,
}

impl Default for EffectsState {
    fn default() -> Self {
        Self {
            old_screen_enabled: false,
            scanlines_enabled: false,
            scanlines_mode: 0,
            scanline_intensity: 0.3,
            pixel_separation_enabled: false,
            pixel_separation_mode: 0,
            pixel_separation_strength: 0.3,
            matrix_spacing: 0.1,
            matrix_background_color: [0.0, 0.0, 0.0],
            matrix_inner_square_enabled: true,
            matrix_inner_square_size: 0.7,
            pillow_enabled: false,
            pillow_strength: 0.2,
            vignette_enabled: false,
            vignette_strength: 1.5,
            glass_enabled: false,
            glass_strength: 0.4,
            noise_enabled: false,
            noise_strength: 0.5,
            analog_enabled: false,
            analog_strength: 1.0,
            afterglow_enabled: false,
            afterglow_strength: 0.7,
            wiggling_enabled: false,
            wiggling_strength: 0.8,
            chromatic_aberration_enabled: false,
            chromatic_aberration_strength: 1.0,
            screen_flicker_enabled: false,
            screen_flicker_strength: 0.5,
            rolling_bars_enabled: false,
            rolling_bars_strength: 0.8,
            frame_ghosting_enabled: false,
            frame_ghosting_strength: 0.7,
            vhs_tracking_enabled: false,
            vhs_tracking_strength: 1.0,
            rf_interference_enabled: false,
            rf_interference_strength: 0.6,
            dropout_lines_enabled: false,
            dropout_lines_strength: 0.3,
            color_bleeding_enabled: false,
            color_bleeding_strength: 0.5,
            bloom_glow_enabled: false,
            bloom_glow_strength: 0.8,
            tape_desync_enabled: false,
            tape_desync_strength: 0.5,
            tape_desync_offset: 0.0,
            tape_desync_speed: 0.02,
            horizontal_sync_loss_enabled: false,
            horizontal_sync_loss_strength: 0.4,
            horizontal_sync_loss_frequency: 0.1,
            horizontal_sync_loss_offset: 0.0,
            tape_speed_variation_enabled: false,
            tape_speed_variation_strength: 0.3,
            tape_speed_variation_rate: 0.05,
            tracking_lines_enabled: false,
            tracking_lines_strength: 0.6,
            tracking_lines_position: 0.0,
            chroma_shift_enabled: false,
            chroma_shift_strength: 0.4,
            chroma_shift_horizontal: 2.0,
            chroma_shift_vertical: 1.0,
            head_clogging_enabled: false,
            head_clogging_strength: 0.3,
            head_clogging_bands: 3,
            screen_burnin_enabled: false,
            screen_burnin_strength: 0.4,
            interlacing_enabled: false,
            interlacing_strength: 0.6,
            tape_speed_factor: 1.0,
            head_clog_timer: 0.0,
        }
    }
}

/// What [`EffectsState::apply`] did not set.
#[derive(Debug, Default, PartialEq)]
pub struct Rejected {
    /// Names that are not effect parameters.
    pub unknown: Vec<String>,
    /// Parameters given a value of the wrong type or out of range.
    pub invalid: Vec<String>,
}

impl EffectsState {
    fn as_map(&self) -> Map<String, Value> {
        match serde_json::to_value(self) {
            Ok(Value::Object(map)) => map,
            _ => Map::new(),
        }
    }

    /// Effect names: every `<name>_enabled` field without the suffix, sorted (as the API lists them).
    pub fn effect_names() -> Vec<String> {
        let mut names: Vec<String> =
            Self::default().as_map().keys().filter_map(|k| k.strip_suffix("_enabled").map(str::to_owned)).collect();
        names.sort();
        names
    }

    pub fn has_field(name: &str) -> bool {
        Self::default().as_map().contains_key(name)
    }

    pub fn get(&self, field: &str) -> Option<Value> {
        self.as_map().remove(field)
    }

    pub fn is_enabled(&self, effect: &str) -> bool {
        self.get(&format!("{effect}_enabled")).and_then(|v| v.as_bool()).unwrap_or(false)
    }

    /// The `<name>_strength` field, or the one strength-like field the effect uses
    /// (`scanline_intensity` for scanlines).
    pub fn strength_field(effect: &str) -> Option<String> {
        let candidates = [
            format!("{effect}_strength"),
            if effect == "scanlines" { "scanline_intensity".into() } else { String::new() },
        ];
        candidates.into_iter().find(|c| !c.is_empty() && Self::has_field(c))
    }

    /// Sets fields from a JSON object and returns the ones it could not set. Keeps the
    /// `scanlines_enabled`/`pixel_separation_enabled` flags in step with their modes: a given mode
    /// sets the flag, and enabling without a mode picks the first visible one.
    pub fn apply(&mut self, values: &Map<String, Value>) -> Rejected {
        let mut map = self.as_map();
        let mut rejected = Rejected::default();
        for (k, v) in values {
            match map.get_mut(k) {
                Some(slot) => match coerce_like(slot, v) {
                    Some(v) => *slot = v,
                    None => rejected.invalid.push(k.clone()),
                },
                None => rejected.unknown.push(k.clone()),
            }
        }
        if let Ok(mut next) = serde_json::from_value::<EffectsState>(Value::Object(map)) {
            next.tape_speed_factor = self.tape_speed_factor;
            next.head_clog_timer = self.head_clog_timer;
            let given = |k: &str| values.contains_key(k) && !rejected.invalid.iter().any(|i| i == k);
            let sync = |mode: &mut i32, on: &mut bool, name: &str| {
                if given(&format!("{name}_mode")) {
                    *on = *mode > 0;
                } else if given(&format!("{name}_enabled")) && *on && *mode == 0 {
                    *mode = 1; // mode 0 draws nothing
                }
            };
            sync(&mut next.scanlines_mode, &mut next.scanlines_enabled, "scanlines");
            sync(&mut next.pixel_separation_mode, &mut next.pixel_separation_enabled, "pixel_separation");
            *self = next;
        }
        rejected
    }

    pub fn set(&mut self, field: &str, value: Value) -> bool {
        let mut m = Map::new();
        m.insert(field.to_owned(), value);
        self.apply(&m) == Rejected::default()
    }

    /// `toggle_effect`: flips `<name>_enabled`. Returns the new value, or None for an unknown effect.
    pub fn toggle(&mut self, effect: &str) -> Option<bool> {
        let field = format!("{effect}_enabled");
        let now = !self.get(&field)?.as_bool()?;
        self.set(&field, Value::Bool(now));
        Some(now)
    }

    /// `toggle_scanlines`: cycles Off → Light → Intensive.
    pub fn cycle_scanlines(&mut self) -> &'static str {
        self.scanlines_mode = (self.scanlines_mode + 1).rem_euclid(SCANLINES_MODES.len() as i32);
        self.scanlines_enabled = self.scanlines_mode > 0;
        SCANLINES_MODES[self.scanlines_mode as usize]
    }

    /// `toggle_pixel_separation`: cycles through the pixel separation modes.
    pub fn cycle_pixel_separation(&mut self) -> &'static str {
        self.pixel_separation_mode = (self.pixel_separation_mode + 1).rem_euclid(PIXEL_SEPARATION_MODES.len() as i32);
        self.pixel_separation_enabled = self.pixel_separation_mode > 0;
        PIXEL_SEPARATION_MODES[self.pixel_separation_mode as usize]
    }

    /// `update_tape_effects`: per-frame animation of the tape artefacts. Returns true if anything moved.
    pub fn update_tape(&mut self, time: f64, frame_time: f64, rng: &mut Rng) -> bool {
        let mut changed = false;
        if self.tape_desync_enabled {
            let drift_speed = (self.tape_desync_speed * self.tape_desync_strength) as f64;
            let mut drift = (time * drift_speed * 0.5).sin() * 20.0;
            if rng.next_f64() < 0.01 {
                drift += (rng.next_f64() - 0.5) * 10.0 * self.tape_desync_strength as f64;
            }
            self.tape_desync_offset = (drift * self.tape_desync_strength as f64) as f32;
            changed = true;
        }
        if self.horizontal_sync_loss_enabled {
            if rng.next_f64() < self.horizontal_sync_loss_frequency as f64 * frame_time {
                self.horizontal_sync_loss_offset = rng.uniform(-50.0, 50.0) as f32 * self.horizontal_sync_loss_strength;
            } else {
                self.horizontal_sync_loss_offset *= 0.9;
                if self.horizontal_sync_loss_offset.abs() < 0.1 {
                    self.horizontal_sync_loss_offset = 0.0;
                }
            }
            changed = true;
        }
        if self.tracking_lines_enabled {
            self.tracking_lines_position += (frame_time * 0.1) as f32 * self.tracking_lines_strength;
            if self.tracking_lines_position > 1.0 {
                self.tracking_lines_position -= 1.0;
            }
            changed = true;
        }
        if self.tape_speed_variation_enabled {
            let cycle = time * self.tape_speed_variation_rate as f64;
            self.tape_speed_factor = 1.0
                + ((cycle.sin() * 0.05 + (cycle * 2.3).sin() * 0.02) * self.tape_speed_variation_strength as f64)
                    as f32;
            changed = true;
        }
        if self.chroma_shift_enabled {
            let phase = time * 0.3;
            self.chroma_shift_horizontal = 2.0 + phase.sin() as f32 * self.chroma_shift_strength;
            self.chroma_shift_vertical = 1.0 + (phase * 1.7).cos() as f32 * self.chroma_shift_strength * 0.5;
            changed = true;
        }
        if self.head_clogging_enabled {
            // Python re-rolls band positions every 2 s, but no shader reads them.
            self.head_clog_timer += frame_time as f32;
            if self.head_clog_timer > 2.0 {
                self.head_clog_timer = 0.0;
                changed = true;
            }
        }
        changed
    }
}

/// Converts `v` to the JSON type already in `slot` (ints given for floats, numbers for bools, ...).
/// `None` if it does not fit.
fn coerce_like(slot: &Value, v: &Value) -> Option<Value> {
    match (slot, v) {
        (Value::Bool(_), Value::Bool(_)) => Some(v.clone()),
        (Value::Bool(_), Value::Number(n)) => Some(Value::Bool(n.as_f64()? != 0.0)),
        (Value::Number(s), Value::Number(n)) if s.is_i64() || s.is_u64() => {
            let n = n.as_f64()?;
            (n >= i32::MIN as f64 && n <= i32::MAX as f64).then(|| Value::from(n as i64))
        }
        (Value::Number(_), Value::Number(_)) => Some(v.clone()),
        (Value::Number(_), Value::Bool(b)) => Some(Value::from(*b as i64)),
        (Value::Array(s), Value::Array(a)) => (s.len() == a.len() && a.iter().all(Value::is_number)).then(|| v.clone()),
        _ => None,
    }
}

/// UI metadata for one effect, from the Python effect modules' registrations.
#[derive(Debug, Clone, Deserialize)]
pub struct EffectUniform {
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(default)]
    pub min: Option<f64>,
    #[serde(default)]
    pub max: Option<f64>,
    #[serde(default)]
    pub default: Option<Value>,
    #[serde(default)]
    pub label: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct EffectDescriptor {
    #[serde(default)]
    pub shader_includes: Vec<String>,
    pub uniforms: std::collections::BTreeMap<String, EffectUniform>,
    #[serde(default)]
    pub render_pass: String,
}

/// Descriptors of the 20 registered effects, keyed by effect name.
pub fn descriptors() -> std::collections::BTreeMap<String, EffectDescriptor> {
    serde_json::from_str(include_str!("../data/effects.json")).expect("bundled effects.json is valid")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn effect_names_match_the_python_api() {
        let names = EffectsState::effect_names();
        // Python also lists "background" (a leftover flag of the removed background feature).
        assert_eq!(names.len(), 28);
        assert!(names.contains(&"matrix_inner_square".to_string()));
        assert!(names.contains(&"old_screen".to_string()));
        assert!(names.contains(&"tape_speed_variation".to_string()));
        assert_eq!(names[0], "afterglow");
    }

    #[test]
    fn apply_coerces_and_reports_unknown_keys() {
        let mut s = EffectsState::default();
        let rejected = s.apply(json!({"scanlines_mode": 2.0, "vignette_strength": 1, "nope": 1}).as_object().unwrap());
        assert_eq!(rejected, Rejected { unknown: vec!["nope".into()], invalid: vec![] });
        assert_eq!(s.scanlines_mode, 2);
        assert!(s.scanlines_enabled);
        assert_eq!(s.vignette_strength, 1.0);
        assert_eq!(s.toggle("vignette"), Some(true));
        assert_eq!(s.toggle("bogus"), None);
    }

    #[test]
    fn a_bad_value_is_reported_and_does_not_block_the_others() {
        let mut s = EffectsState::default();
        let values = json!({
            "vignette_enabled": true, "scanlines_mode": "Light", "matrix_background_color": [1, 2],
            "head_clogging_bands": 1e12, "glass_strength": null
        });
        let rejected = s.apply(values.as_object().unwrap());
        assert!(rejected.unknown.is_empty());
        let bad = ["glass_strength", "head_clogging_bands", "matrix_background_color", "scanlines_mode"];
        assert_eq!(rejected.invalid, bad);
        let expected = EffectsState { vignette_enabled: true, ..Default::default() };
        assert_eq!(s, expected);
        assert!(s.apply(json!({"matrix_background_color": [1, 0.5, 0]}).as_object().unwrap()).invalid.is_empty());
        assert_eq!(s.matrix_background_color, [1.0, 0.5, 0.0]);
    }

    #[test]
    fn enabling_an_effect_with_modes_picks_a_visible_mode() {
        for name in ["scanlines", "pixel_separation"] {
            let mode = format!("{name}_mode");
            let mut s = EffectsState::default();
            assert!(s.set(&format!("{name}_enabled"), json!(true)));
            assert_eq!(s.get(&mode), Some(json!(1)), "{name}");
            // Off and on again keeps the mode that was chosen.
            s.set(&mode, json!(2));
            s.toggle(name);
            assert_eq!(s.toggle(name), Some(true));
            assert_eq!(s.get(&mode), Some(json!(2)), "{name}");
            // An explicit mode wins.
            let values = json!({format!("{name}_enabled"): true, mode.clone(): 0});
            s.apply(values.as_object().unwrap());
            assert!(!s.is_enabled(name));
        }
    }

    #[test]
    fn strength_fields() {
        assert_eq!(EffectsState::strength_field("scanlines").as_deref(), Some("scanline_intensity"));
        assert_eq!(EffectsState::strength_field("bloom_glow").as_deref(), Some("bloom_glow_strength"));
        assert_eq!(EffectsState::strength_field("old_screen"), None);
    }

    #[test]
    fn cycling_modes_sets_enabled_flags() {
        let mut s = EffectsState::default();
        assert_eq!(s.cycle_scanlines(), "Light");
        assert!(s.scanlines_enabled);
        s.cycle_scanlines();
        assert_eq!(s.cycle_scanlines(), "Off");
        assert!(!s.scanlines_enabled);
        assert_eq!(s.cycle_pixel_separation(), "LCD Grid");
    }

    #[test]
    fn tape_animation_moves_tracking_lines_and_wraps() {
        let mut s = EffectsState { tracking_lines_enabled: true, tracking_lines_strength: 1.0, ..Default::default() };
        let mut rng = Rng::new(1);
        for _ in 0..11 {
            assert!(s.update_tape(0.0, 1.0, &mut rng));
        }
        assert!((s.tracking_lines_position - 0.1).abs() < 1e-4, "{}", s.tracking_lines_position);
    }

    #[test]
    fn descriptors_load() {
        let d = descriptors();
        assert_eq!(d.len(), 20);
        assert_eq!(d["scanlines"].uniforms["u_scanlines_mode"].max, Some(2.0));
    }
}
