//! Display presets (port of `features/presets.py`).
//!
//! Applying a preset is a full reset to `DEFAULT_STATE` followed by the preset's overrides. [`plan`]
//! computes the resulting state without changing anything; the caller (the kernel's state and
//! palette services) applies it. The data lives in `data/presets.json`: `default_state` and each
//! preset's `overrides` are the Python data verbatim, so they diff cleanly against the original.
//!
//! Deliberate differences from Python (each preset's `port.note` in the JSON gives the reasoning):
//! - **Palette.** Python's preset data was written against an older palette enum (0 = black and
//!   white, 1 = green 1-bit, 2 = colour-grade, 3 = adaptive), so against today's enum (0 Famous,
//!   1 Colour-grade, 2 Adaptive) "Old Computer Monitor", "Oscilloscope" and "Vintage Computer" came
//!   out red 2-bit, every `2` became Adaptive, `3` was clamped, and every preset without a palette
//!   showed the selected famous palette instead of black and white. The port ignores
//!   `palette_mode`/`color_grade_*` and applies the intended palette ([`Preset::palette`]).
//! - **Vintage Computer** uses dither mode 9 (None): Python's 8 was commented "No dithering" from
//!   before "Pattern-based" was inserted at 8.
//! - [`DROPPED_KEYS`] (window size, viewport border, fullscreen) are not applied. In Python they were
//!   plain state writes: the window was never resized, fullscreen was never left, and the border
//!   needed a pattern library that does not exist.
//! - Python reset the colour-grade base/bits to red 2-bit even when the preset's palette was not a
//!   colour grade; [`PresetPlan::palette_over`] keeps the current ones.

use std::sync::OnceLock;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::effects::EffectsState;
use crate::palettes::{self, Selection, ADAPTIVE, COLOR_GRADE, FAMOUS};
use crate::render_state::DITHER_MODES;

/// Canvas keys, applied by the caller only when they differ from the current values (in Python a
/// resize recreates the render buffers, clearing afterglow and burn-in).
pub const DISPLAY_KEYS: [&str; 4] = ["pixel_width", "pixel_height", "scale_factor", "pixel_aspect_ratio"];
/// Python's palette keys, superseded by [`Preset::palette`].
pub const PALETTE_KEYS: [&str; 3] = ["palette_mode", "color_grade_base", "color_grade_bitness"];
/// Dither keys (`pattern_id` is accepted, though no preset sets it).
pub const DITHER_KEYS: [&str; 2] = ["dither_mode", "pattern_id"];
/// `DEFAULT_STATE` keys the port does not apply (see the module docs).
pub const DROPPED_KEYS: [&str; 6] = [
    "window_width",
    "window_height",
    "viewport_border_enabled",
    "viewport_border_width",
    "viewport_border_color",
    "fullscreen",
];

/// The palette a preset selects.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum PaletteSpec {
    /// A famous palette, by name (see [`palettes::famous`]). An empty name keeps the famous
    /// palette currently selected (what Python showed for presets without a palette).
    Famous { name: String },
    /// A colour grade: base name (see [`palettes::grade_bases`]) and bit depth (1, 2, 4 or 8).
    ColorGrade { base: String, bits: u32 },
    /// The adaptive (k-means) palette, keeping the current colour count.
    Adaptive,
}

impl PaletteSpec {
    /// `current` with this palette selected. Fields the spec does not name (the famous index for a
    /// colour grade, the adaptive colour count, ...) keep their values.
    pub fn apply_to(&self, current: &Selection) -> Selection {
        let mut s = current.clone();
        match self {
            PaletteSpec::Famous { name } => {
                s.mode = FAMOUS;
                if let Some(i) = palettes::famous().iter().position(|p| &p.name == name) {
                    s.famous_index = i;
                }
            }
            PaletteSpec::ColorGrade { base, bits } => {
                s.mode = COLOR_GRADE;
                if let Some(i) = palettes::grade_bases().iter().position(|b| &b.name == base) {
                    s.grade_base = i;
                }
                if palettes::bitness_values().contains(bits) {
                    s.grade_bits = *bits;
                }
            }
            PaletteSpec::Adaptive => s.mode = ADAPTIVE,
        }
        s
    }

    /// True if every name and bit depth refers to bundled palette data.
    pub fn is_valid(&self) -> bool {
        match self {
            PaletteSpec::Famous { name } => name.is_empty() || palettes::famous().iter().any(|p| &p.name == name),
            PaletteSpec::ColorGrade { base, bits } => {
                palettes::grade_bases().iter().any(|b| &b.name == base) && palettes::bitness_values().contains(bits)
            }
            PaletteSpec::Adaptive => true,
        }
    }
}

/// One preset, in registry order (see [`all`]).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Preset {
    pub name: String,
    pub description: String,
    /// Default key binding, in the Python config's notation (`"CTRL+1"`).
    pub hotkey: Option<String>,
    /// The Python overrides of `DEFAULT_STATE`, verbatim (palette keys use the old enum).
    pub overrides: Map<String, Value>,
    /// The palette the port applies (the intended one, see the module docs).
    pub palette: PaletteSpec,
    /// Port correction of the dither mode, replacing the overridden one.
    pub dither_mode_fix: Option<i32>,
    /// Why the port's palette or dither mode differs from what Python produced.
    pub note: Option<String>,
}

/// The complete state a preset produces. The caller applies it.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PresetPlan {
    pub name: String,
    pub pixel_width: u32,
    pub pixel_height: u32,
    /// Python's `scale_factor`.
    pub scale: u32,
    pub pixel_aspect_ratio: f32,
    /// The palette over the startup selection. Use [`PresetPlan::palette_over`] to keep the current
    /// famous index, adaptive colour count and (for non-grade palettes) colour grade, as Python
    /// kept the first two.
    pub palette: Selection,
    pub palette_spec: PaletteSpec,
    /// Clamped to the dither modes, as Python's `set_dither_mode`.
    pub dither_mode: i32,
    /// `None`: keep the current pattern (no preset sets one).
    pub pattern_id: Option<i32>,
    /// `EffectsState::default()` with [`PresetPlan::effect_values`] applied.
    pub effects: EffectsState,
    /// Exactly the effect fields Python writes (every effect key of `DEFAULT_STATE`, merged with
    /// the overrides). Python leaves the other effect fields (tape animation, matrix settings) as
    /// they were; [`PresetPlan::apply_effects`] does the same.
    pub effect_values: Map<String, Value>,
    /// Override keys that map to nothing (Python logged a warning for each). Empty for every
    /// bundled preset.
    pub unknown_keys: Vec<String>,
}

impl PresetPlan {
    /// The palette selection after applying the preset on top of `current`.
    pub fn palette_over(&self, current: &Selection) -> Selection {
        self.palette_spec.apply_to(current)
    }

    /// Writes the preset's effect fields into `effects`, leaving the others alone (Python parity).
    pub fn apply_effects(&self, effects: &mut EffectsState) {
        effects.apply(&self.effect_values);
    }
}

#[derive(Deserialize)]
struct RawPort {
    palette: Option<PaletteSpec>,
    dither_mode: Option<i32>,
    note: Option<String>,
}

#[derive(Deserialize)]
struct RawPreset {
    name: String,
    description: String,
    hotkey: Option<String>,
    #[serde(default)]
    overrides: Map<String, Value>,
    port: Option<RawPort>,
}

#[derive(Deserialize)]
struct RawData {
    default_state: Map<String, Value>,
    default_palette: PaletteSpec,
    presets: Vec<RawPreset>,
}

struct Data {
    default_state: Map<String, Value>,
    presets: Vec<Preset>,
}

fn data() -> &'static Data {
    static DATA: OnceLock<Data> = OnceLock::new();
    DATA.get_or_init(|| {
        let raw: RawData =
            serde_json::from_str(include_str!("../data/presets.json")).expect("bundled presets.json is valid");
        let presets = raw
            .presets
            .into_iter()
            .map(|p| {
                let port = p.port.unwrap_or(RawPort { palette: None, dither_mode: None, note: None });
                Preset {
                    name: p.name,
                    description: p.description,
                    hotkey: p.hotkey,
                    overrides: p.overrides,
                    palette: port.palette.unwrap_or_else(|| raw.default_palette.clone()),
                    dither_mode_fix: port.dither_mode,
                    note: port.note,
                }
            })
            .collect();
        Data { default_state: raw.default_state, presets }
    })
}

/// Every preset, in Python's registry order (the order of the UI list).
pub fn all() -> &'static [Preset] {
    &data().presets
}

pub fn get(name: &str) -> Option<&'static Preset> {
    all().iter().find(|p| p.name == name)
}

pub fn names() -> Vec<&'static str> {
    all().iter().map(|p| p.name.as_str()).collect()
}

/// Python's `DEFAULT_STATE`, verbatim (57 keys).
pub fn default_state() -> &'static Map<String, Value> {
    &data().default_state
}

/// The state preset `name` produces, or `None` for an unknown name.
pub fn plan(name: &str) -> Option<PresetPlan> {
    let preset = get(name)?;
    let mut values = default_state().clone();
    values.extend(preset.overrides.iter().map(|(k, v)| (k.clone(), v.clone())));

    let mut effect_values = Map::new();
    let mut unknown_keys = Vec::new();
    for (key, value) in &values {
        let k = key.as_str();
        if DISPLAY_KEYS.contains(&k)
            || PALETTE_KEYS.contains(&k)
            || DITHER_KEYS.contains(&k)
            || DROPPED_KEYS.contains(&k)
        {
            continue;
        }
        if EffectsState::has_field(k) {
            effect_values.insert(key.clone(), value.clone());
        } else if preset.overrides.contains_key(k) {
            unknown_keys.push(key.clone());
        }
    }

    let number = |key: &str| values.get(key).and_then(Value::as_f64);
    let dither = preset.dither_mode_fix.map(f64::from).or_else(|| number("dither_mode")).unwrap_or(0.0) as i32;
    let mut effects = EffectsState::default();
    effects.apply(&effect_values);

    Some(PresetPlan {
        name: preset.name.clone(),
        pixel_width: number("pixel_width").unwrap_or(256.0) as u32,
        pixel_height: number("pixel_height").unwrap_or(192.0) as u32,
        scale: number("scale_factor").unwrap_or(4.0) as u32,
        pixel_aspect_ratio: number("pixel_aspect_ratio").unwrap_or(1.0) as f32,
        palette: preset.palette.apply_to(&Selection::default()),
        palette_spec: preset.palette.clone(),
        dither_mode: dither.clamp(0, DITHER_MODES.len() as i32 - 1),
        pattern_id: number("pattern_id").map(|v| v as i32),
        effects,
        effect_values,
        unknown_keys,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// State after Python's `apply_preset` on fresh managers (`StateManagerModule`,
    /// `PaletteManagerModule`, `EffectsManager`): name, pixel width, height, scale factor, pixel
    /// aspect ratio, dither mode, palette mode, colour-grade base, bitness, and the effect fields
    /// that differ from a fresh `EffectsState`.
    const PYTHON: &str = r#"[
    ["Clean",256,192,4,1.0,0,0,0,2,{}],
    ["Classic CRT TV",320,240,3,1.0,1,2,6,4,{"old_screen_enabled":true,"scanlines_enabled":true,"scanlines_mode":1,"scanline_intensity":0.4,"pixel_separation_enabled":true,"pixel_separation_mode":2,"pixel_separation_strength":0.4,"pillow_enabled":true,"vignette_enabled":true,"vignette_strength":1.0,"glass_enabled":true,"glass_strength":0.3,"noise_enabled":true,"noise_strength":0.3,"chromatic_aberration_enabled":true,"chromatic_aberration_strength":0.6}],
    ["Old Computer Monitor",256,192,4,1.0,0,1,0,2,{"old_screen_enabled":true,"scanlines_enabled":true,"scanlines_mode":2,"scanline_intensity":0.5,"pixel_separation_enabled":true,"pixel_separation_mode":1,"pixel_separation_strength":0.2,"glass_enabled":true,"afterglow_enabled":true,"afterglow_strength":0.8,"screen_flicker_enabled":true,"screen_flicker_strength":0.3}],
    ["VHS Tape",256,192,4,1.0,0,0,0,2,{"old_screen_enabled":true,"noise_enabled":true,"noise_strength":0.6,"analog_enabled":true,"analog_strength":1.5,"chromatic_aberration_enabled":true,"chromatic_aberration_strength":1.2,"rolling_bars_enabled":true,"rolling_bars_strength":0.5,"vhs_tracking_enabled":true,"vhs_tracking_strength":1.2,"dropout_lines_enabled":true,"dropout_lines_strength":0.7,"color_bleeding_enabled":true}],
    ["Arcade Machine",256,192,4,1.0,0,2,0,2,{"old_screen_enabled":true,"scanlines_enabled":true,"scanlines_mode":2,"scanline_intensity":0.4,"pixel_separation_enabled":true,"pixel_separation_mode":2,"pixel_separation_strength":0.4,"pillow_enabled":true,"pillow_strength":0.1,"glass_enabled":true,"glass_strength":0.5,"bloom_glow_enabled":true,"screen_burnin_enabled":true,"screen_burnin_strength":0.2}],
    ["Broken TV",256,192,4,1.0,0,0,0,2,{"old_screen_enabled":true,"noise_enabled":true,"noise_strength":0.8,"wiggling_enabled":true,"wiggling_strength":1.5,"screen_flicker_enabled":true,"screen_flicker_strength":1.2,"rolling_bars_enabled":true,"rolling_bars_strength":1.5,"vhs_tracking_enabled":true,"vhs_tracking_strength":2.0,"rf_interference_enabled":true,"rf_interference_strength":1.8,"dropout_lines_enabled":true,"dropout_lines_strength":1.5}],
    ["Security Camera",256,192,4,1.0,5,0,0,2,{"old_screen_enabled":true,"vignette_enabled":true,"vignette_strength":2.0,"noise_enabled":true,"noise_strength":0.4,"frame_ghosting_enabled":true,"frame_ghosting_strength":1.2,"dropout_lines_enabled":true,"interlacing_enabled":true,"interlacing_strength":1.0}],
    ["Film Projection",256,192,4,1.0,0,0,0,2,{"old_screen_enabled":true,"vignette_enabled":true,"noise_enabled":true,"noise_strength":0.3,"screen_flicker_enabled":true,"screen_flicker_strength":0.6,"frame_ghosting_enabled":true,"frame_ghosting_strength":0.3,"bloom_glow_enabled":true,"bloom_glow_strength":0.4}],
    ["Retro Gaming",256,192,4,1.0,2,2,0,2,{"old_screen_enabled":true,"scanlines_enabled":true,"scanlines_mode":1,"scanline_intensity":0.4,"pixel_separation_enabled":true,"pixel_separation_mode":2,"pillow_enabled":true,"chromatic_aberration_enabled":true,"chromatic_aberration_strength":0.6,"bloom_glow_enabled":true,"bloom_glow_strength":0.5}],
    ["Oscilloscope",256,192,4,1.0,0,1,0,2,{"old_screen_enabled":true,"vignette_enabled":true,"vignette_strength":0.8,"glass_enabled":true,"glass_strength":0.6,"afterglow_enabled":true,"afterglow_strength":0.9,"bloom_glow_enabled":true,"bloom_glow_strength":1.2}],
    ["Bad Reception",256,192,4,1.0,0,0,0,2,{"old_screen_enabled":true,"noise_enabled":true,"noise_strength":0.7,"analog_enabled":true,"analog_strength":2.0,"wiggling_enabled":true,"rolling_bars_enabled":true,"rolling_bars_strength":1.0,"rf_interference_enabled":true,"rf_interference_strength":1.5,"dropout_lines_enabled":true,"dropout_lines_strength":0.6}],
    ["Portable TV",256,192,4,1.0,0,0,0,2,{"old_screen_enabled":true,"scanlines_enabled":true,"scanlines_mode":1,"scanline_intensity":0.5,"vignette_enabled":true,"vignette_strength":2.5,"noise_enabled":true,"noise_strength":0.4,"chromatic_aberration_enabled":true,"screen_flicker_enabled":true,"screen_flicker_strength":0.4}],
    ["Surveillance Monitor",256,192,4,1.0,0,0,0,2,{"old_screen_enabled":true,"scanlines_enabled":true,"scanlines_mode":1,"vignette_enabled":true,"vignette_strength":1.0,"afterglow_enabled":true,"afterglow_strength":0.4,"screen_burnin_enabled":true,"screen_burnin_strength":0.8,"interlacing_enabled":true}],
    ["Drive-In Theater",256,192,4,1.0,0,0,0,2,{"old_screen_enabled":true,"vignette_enabled":true,"vignette_strength":3.0,"noise_enabled":true,"screen_flicker_enabled":true,"screen_flicker_strength":0.8,"frame_ghosting_enabled":true,"frame_ghosting_strength":0.5,"bloom_glow_enabled":true,"bloom_glow_strength":0.6}],
    ["Professional Monitor",256,192,4,1.0,0,0,0,2,{"old_screen_enabled":true,"scanlines_enabled":true,"scanlines_mode":1,"scanline_intensity":0.2,"pixel_separation_enabled":true,"pixel_separation_mode":2,"pixel_separation_strength":0.2,"glass_enabled":true,"glass_strength":0.2,"color_bleeding_enabled":true,"color_bleeding_strength":0.3}],
    ["Retro Future",256,192,4,1.0,0,2,0,2,{"old_screen_enabled":true,"scanlines_enabled":true,"scanlines_mode":2,"scanline_intensity":0.6,"afterglow_enabled":true,"afterglow_strength":0.6,"chromatic_aberration_enabled":true,"chromatic_aberration_strength":1.5,"rf_interference_enabled":true,"rf_interference_strength":0.4,"bloom_glow_enabled":true,"bloom_glow_strength":1.0}],
    ["Home Video",256,192,4,1.0,0,0,0,2,{"old_screen_enabled":true,"noise_enabled":true,"noise_strength":0.3,"frame_ghosting_enabled":true,"frame_ghosting_strength":0.6,"vhs_tracking_enabled":true,"vhs_tracking_strength":0.4,"color_bleeding_enabled":true,"color_bleeding_strength":0.8,"interlacing_enabled":true,"interlacing_strength":0.8}],
    ["Damaged Film",256,192,4,1.0,0,0,0,2,{"old_screen_enabled":true,"vignette_enabled":true,"vignette_strength":2.0,"noise_enabled":true,"noise_strength":0.6,"screen_flicker_enabled":true,"screen_flicker_strength":1.0,"frame_ghosting_enabled":true,"frame_ghosting_strength":0.8,"dropout_lines_enabled":true,"dropout_lines_strength":1.0}],
    ["Analog Glitch",256,192,4,1.0,0,0,0,2,{"old_screen_enabled":true,"analog_enabled":true,"analog_strength":2.5,"chromatic_aberration_enabled":true,"chromatic_aberration_strength":2.5,"frame_ghosting_enabled":true,"frame_ghosting_strength":1.5,"rf_interference_enabled":true,"rf_interference_strength":2.0,"dropout_lines_enabled":true,"dropout_lines_strength":1.2,"color_bleeding_enabled":true,"color_bleeding_strength":1.5}],
    ["Vintage Computer",256,192,4,1.0,8,1,0,2,{"old_screen_enabled":true,"scanlines_enabled":true,"scanlines_mode":2,"scanline_intensity":0.7,"pixel_separation_enabled":true,"pixel_separation_mode":3,"pixel_separation_strength":0.6,"glass_enabled":true,"glass_strength":0.5,"afterglow_enabled":true,"afterglow_strength":0.9,"screen_burnin_enabled":true,"screen_burnin_strength":0.5}],
    ["News Broadcast",256,192,4,1.0,0,0,0,2,{"old_screen_enabled":true,"scanlines_enabled":true,"scanlines_mode":1,"analog_enabled":true,"analog_strength":0.6,"chromatic_aberration_enabled":true,"chromatic_aberration_strength":0.4,"color_bleeding_enabled":true,"interlacing_enabled":true,"interlacing_strength":0.7}],
    ["Micro Display",256,192,4,1.0,0,0,0,2,{"old_screen_enabled":true,"pixel_separation_enabled":true,"pixel_separation_mode":1,"pixel_separation_strength":0.8,"vignette_enabled":true,"vignette_strength":3.0,"chromatic_aberration_enabled":true,"chromatic_aberration_strength":0.6,"bloom_glow_enabled":true,"bloom_glow_strength":0.3}],
    ["Newspaper Print",256,192,4,1.0,4,0,0,2,{}],
    ["High Quality Dither",256,192,4,1.0,2,2,0,2,{}],
    ["Blue Noise Art",256,192,4,1.0,3,2,0,2,{}],
    ["Retro Mac",256,192,4,1.0,6,0,0,2,{"old_screen_enabled":true,"pixel_separation_enabled":true,"pixel_separation_mode":3}]
    ]"#;

    fn python_rows() -> Vec<Vec<Value>> {
        serde_json::from_str(PYTHON).unwrap()
    }

    #[test]
    fn count_order_and_names() {
        let names = names();
        assert_eq!(names.len(), 26);
        assert_eq!(names[0], "Clean");
        assert_eq!(names[1], "Classic CRT TV");
        assert_eq!(names[25], "Retro Mac");
        let python: Vec<String> = python_rows().iter().map(|r| r[0].as_str().unwrap().to_owned()).collect();
        assert_eq!(names, python);
        assert_eq!(get("Clean").unwrap().description, "No effects - clean display");
        assert_eq!(get("Classic CRT TV").unwrap().hotkey.as_deref(), Some("CTRL+1"));
        assert_eq!(get("Clean").unwrap().hotkey.as_deref(), Some("CTRL+0"));
        assert_eq!(all().iter().filter(|p| p.hotkey.is_some()).count(), 10);
        assert_eq!(default_state().len(), 57);
        assert!(plan("Nope").is_none());
    }

    #[test]
    fn every_preset_matches_python_except_the_documented_fixes() {
        for row in python_rows() {
            let name = row[0].as_str().unwrap();
            let p = plan(name).unwrap();
            let num = |i: usize| row[i].as_f64().unwrap();
            assert_eq!(
                (p.pixel_width, p.pixel_height, p.scale),
                (num(1) as u32, num(2) as u32, num(3) as u32),
                "{name}"
            );
            assert_eq!(p.pixel_aspect_ratio, num(4) as f32, "{name}");
            let python_dither = num(5) as i32;
            if name == "Vintage Computer" {
                assert_eq!((python_dither, p.dither_mode), (8, 9));
            } else {
                assert_eq!(p.dither_mode, python_dither, "{name}");
            }
            assert_eq!(p.pattern_id, None);
            assert!(p.unknown_keys.is_empty(), "{name}: {:?}", p.unknown_keys);

            // Effects: a fresh state with Python's differences, built without `EffectsState::apply`.
            let mut expected = serde_json::to_value(EffectsState::default()).unwrap();
            for (k, v) in row[9].as_object().unwrap() {
                assert!(expected.get(k).is_some(), "{name}: Python field {k} missing in Rust");
                expected[k] = v.clone();
            }
            let expected: EffectsState = serde_json::from_value(expected).unwrap();
            assert_eq!(p.effects, expected, "{name}");
        }
    }

    #[test]
    fn clean_resets_every_effect() {
        let p = plan("Clean").unwrap();
        assert_eq!(p.effects, EffectsState::default());
        // 57 keys: 4 display, 3 palette, 1 dither, 6 dropped, 43 effect fields.
        assert_eq!(p.effect_values.len(), 43);
    }

    #[test]
    fn plan_field_by_field() {
        let p = plan("Classic CRT TV").unwrap();
        assert_eq!((p.pixel_width, p.pixel_height, p.scale, p.dither_mode), (320, 240, 3, 1));
        assert_eq!((p.palette.mode, p.palette.grade_base, p.palette.grade_bits), (COLOR_GRADE, 6, 4));
        assert_eq!(p.palette.label(), "white 4-bit");
        let e = &p.effects;
        assert!(e.old_screen_enabled && e.scanlines_enabled && e.pillow_enabled && e.vignette_enabled);
        assert_eq!((e.scanlines_mode, e.scanline_intensity), (1, 0.4));
        assert_eq!((e.pillow_strength, e.vignette_strength, e.glass_strength, e.noise_strength), (0.2, 1.0, 0.3, 0.3));
        assert!(e.chromatic_aberration_enabled && e.pixel_separation_enabled);
        assert_eq!(
            (e.chromatic_aberration_strength, e.pixel_separation_mode, e.pixel_separation_strength),
            (0.6, 2, 0.4)
        );
        assert!(!e.analog_enabled && !e.afterglow_enabled && !e.vhs_tracking_enabled);

        let p = plan("Old Computer Monitor").unwrap();
        assert_eq!((p.pixel_width, p.pixel_height, p.scale, p.dither_mode), (256, 192, 4, 0));
        assert_eq!(p.palette.label(), "green 1-bit");
        let e = &p.effects;
        assert_eq!((e.scanlines_mode, e.scanline_intensity, e.afterglow_strength), (2, 0.5, 0.8));
        assert_eq!((e.glass_enabled, e.glass_strength), (true, 0.4));
        assert_eq!((e.screen_flicker_enabled, e.screen_flicker_strength), (true, 0.3));
        assert_eq!((e.pixel_separation_mode, e.pixel_separation_strength), (1, 0.2));

        let p = plan("Vintage Computer").unwrap();
        assert_eq!((p.dither_mode, DITHER_MODES[p.dither_mode as usize]), (9, "None"));
        assert_eq!(p.palette.label(), "green 1-bit");

        let p = plan("Security Camera").unwrap();
        assert_eq!(p.dither_mode, 5);
        // No palette of its own: the selected famous palette, as Python showed it.
        assert_eq!(p.palette.label(), "Commodore 64");
        assert_eq!((p.effects.frame_ghosting_strength, p.effects.vignette_strength), (1.2, 2.0));
        assert_eq!((p.effects.dropout_lines_enabled, p.effects.dropout_lines_strength), (true, 0.3));
    }

    #[test]
    fn intended_palettes() {
        let bw = PaletteSpec::ColorGrade { base: "white".into(), bits: 1 };
        let green = PaletteSpec::ColorGrade { base: "green".into(), bits: 1 };
        let expect = |name: &str| plan(name).unwrap().palette_spec;
        for name in ["Old Computer Monitor", "Oscilloscope", "Vintage Computer"] {
            assert_eq!(expect(name), green, "{name}");
        }
        assert_eq!(expect("Classic CRT TV"), PaletteSpec::ColorGrade { base: "white".into(), bits: 4 });
        assert_eq!(expect("Retro Future"), PaletteSpec::ColorGrade { base: "cyan".into(), bits: 2 });
        for name in ["Arcade Machine", "Retro Gaming", "High Quality Dither", "Blue Noise Art"] {
            assert_eq!(expect(name), PaletteSpec::Adaptive, "{name}");
        }
        for name in ["Newspaper Print", "Retro Mac"] {
            assert_eq!(expect(name), bw, "{name}");
        }
        // Presets without a palette keep Python's visible result: the selected famous palette.
        for name in ["Clean", "VHS Tape", "Professional Monitor", "Security Camera"] {
            assert_eq!(expect(name), PaletteSpec::Famous { name: String::new() }, "{name}");
        }
        for p in all() {
            assert!(p.palette.is_valid(), "{}", p.name);
            // Every preset whose palette or dither mode was reinterpreted says why.
            if p.overrides.contains_key("palette_mode") || p.dither_mode_fix.is_some() {
                assert!(p.note.is_some(), "{}", p.name);
            }
        }
    }

    #[test]
    fn palette_over_keeps_what_the_preset_does_not_set() {
        let current = Selection { mode: FAMOUS, famous_index: 5, grade_base: 3, grade_bits: 8, adaptive_colors: 32 };
        let adaptive = plan("Arcade Machine").unwrap();
        assert_eq!(adaptive.palette_over(&current), Selection { mode: ADAPTIVE, ..current.clone() });
        assert_eq!(adaptive.palette.adaptive_colors, Selection::default().adaptive_colors);
        let green = plan("Oscilloscope").unwrap().palette_over(&current);
        assert_eq!(
            (green.mode, green.famous_index, green.grade_base, green.grade_bits, green.adaptive_colors),
            (COLOR_GRADE, 5, 1, 1, 32)
        );
        let famous = PaletteSpec::Famous { name: "NES/Famicom".into() }.apply_to(&current);
        assert_eq!((famous.mode, famous.famous_index), (FAMOUS, 5));
        assert!(!PaletteSpec::ColorGrade { base: "green".into(), bits: 3 }.is_valid());
    }

    #[test]
    fn apply_effects_keeps_fields_outside_the_preset() {
        let mut effects =
            EffectsState { tape_desync_enabled: true, matrix_spacing: 0.5, noise_enabled: true, ..Default::default() };
        plan("Analog Glitch").unwrap().apply_effects(&mut effects);
        assert!(effects.tape_desync_enabled);
        assert_eq!(effects.matrix_spacing, 0.5);
        assert!(!effects.noise_enabled);
        assert_eq!((effects.analog_enabled, effects.analog_strength), (true, 2.5));
    }

    #[test]
    fn plan_serializes() {
        let v = serde_json::to_value(plan("Retro Mac").unwrap()).unwrap();
        assert_eq!(v["palette_spec"]["mode"], "color_grade");
        assert_eq!(v["dither_mode"], 6);
        assert_eq!(v["effects"]["pixel_separation_mode"], 3);
    }
}
