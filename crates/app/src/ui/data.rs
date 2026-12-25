//! What the panels read and write.
//!
//! Panels never touch service state. Once per frame [`Snapshot::gather`] reads it (typed access
//! for state and palette, read-only commands for the rest), the panels draw from that snapshot
//! and queue commands in [`Actions`], and `ui::draw` sends them after drawing.
//!
//! Several services the UI talks to are optional (presets, quotes, overlay menu, recording,
//! video, audio). [`Specs`] holds the command catalogue so panels can check whether a command
//! exists and which parameters it takes, and grey out what is missing instead of failing.

use std::collections::HashMap;

use dither_core::palettes::{Rgb, Selection};
use dither_core::EffectsState;
use dither_kernel::{CommandSpec, Kernel, Value};

use crate::services::palette::PaletteService;
use crate::services::state::{StateService, View};

/// The command catalogue (name -> spec), read once from the kernel.
#[derive(Default, Clone)]
pub struct Specs(HashMap<String, CommandSpec>);

impl Specs {
    pub fn from_kernel(kernel: &Kernel) -> Self {
        let mut map = HashMap::new();
        for d in kernel.describe() {
            if let Some(spec) = d["name"].as_str().and_then(|n| kernel.command(n)) {
                map.insert(spec.name.clone(), spec.clone());
            }
        }
        Self(map)
    }

    #[cfg(test)]
    pub fn insert(&mut self, spec: CommandSpec) {
        self.0.insert(spec.name.clone(), spec);
    }

    pub fn has(&self, cmd: &str) -> bool {
        self.0.contains_key(cmd)
    }

    pub fn has_param(&self, cmd: &str, param: &str) -> bool {
        self.schema(cmd, param).is_some()
    }

    pub fn schema(&self, cmd: &str, param: &str) -> Option<&Value> {
        self.0.get(cmd)?.params.iter().find(|(p, _)| p == param).map(|(_, s)| s)
    }

    /// The first of `candidates` that `cmd` takes as a parameter.
    pub fn pick<'a>(&self, cmd: &str, candidates: &[&'a str]) -> Option<&'a str> {
        candidates.iter().copied().find(|c| self.has_param(cmd, c))
    }

    /// String choices of an `enum` parameter (empty if it has none).
    pub fn choices(&self, cmd: &str, param: &str) -> Vec<String> {
        self.schema(cmd, param)
            .and_then(|s| s["enum"].as_array())
            .map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_owned)).collect())
            .unwrap_or_default()
    }

    /// Whether `cmd {param: value}` would pass the schema's `enum` (true when there is none).
    pub fn accepts(&self, cmd: &str, param: &str, value: &str) -> bool {
        match self.schema(cmd, param) {
            None => false,
            Some(s) => s["enum"].as_array().is_none_or(|a| a.iter().any(|v| v.as_str() == Some(value))),
        }
    }

    /// `cmd` exists and its `action` parameter accepts `action`.
    pub fn has_action(&self, cmd: &str, action: &str) -> bool {
        self.has(cmd) && self.accepts(cmd, "action", action)
    }

    /// Numeric bounds of a parameter, if its schema declares them.
    pub fn bounds(&self, cmd: &str, param: &str) -> (Option<f64>, Option<f64>) {
        let s = self.schema(cmd, param);
        (s.and_then(|s| s["minimum"].as_f64()), s.and_then(|s| s["maximum"].as_f64()))
    }
}

/// Commands queued by the panels this frame.
#[derive(Default, Debug)]
pub struct Actions {
    pub calls: Vec<(String, Value)>,
}

impl Actions {
    pub fn send(&mut self, method: &str, params: Value) {
        self.calls.push((method.to_owned(), params));
    }
}

#[derive(Debug, Clone, Default)]
pub struct PaletteSnap {
    pub selection: Selection,
    pub colors: Vec<Rgb>,
    pub computing: bool,
    pub adaptive_computed: bool,
}

/// Service state the panels draw from. `Value::Null` means "not fetched" or "not available".
#[derive(Debug, Clone, Default)]
pub struct Snapshot {
    pub view: View,
    pub effects: EffectsState,
    pub palette: PaletteSnap,
    /// Parts of `get_state`: `image`, `source`, `loading`, `preset`, `window_size`.
    pub state: Value,
    /// `list_assets` (only while the Assets panel is open).
    pub assets: Value,
    /// `shader_state`.
    pub shader: Value,
    pub presets: Value,
    pub quotes: Value,
    pub menu: Value,
    pub recording: Value,
    /// `recording_settings {}` (settings and choices; only while the Recording panel is open).
    pub recording_settings: Value,
    pub video: Value,
    pub audio: Value,
}

/// The few `get_state` fields the panels use (source, loading, preset, window size), read
/// through typed access: the full `get_state` serialises every effect flag and costs a
/// noticeable share of the frame when polled every frame.
fn light_state(kernel: &Kernel) -> Value {
    use crate::services::{assets::AssetService, presets::PresetService, system::SystemService};
    let mut out = serde_json::Map::new();
    if let Some(a) = kernel.service::<AssetService>() {
        out.insert("image".into(), serde_json::json!(a.current.as_ref().map(|c| &c.name)));
        out.insert("source".into(), serde_json::json!(a.current));
        out.insert("loading".into(), serde_json::json!(a.loading));
    }
    if let Some(p) = kernel.service::<PresetService>() {
        out.insert("preset".into(), serde_json::json!(p.current));
    }
    if let Some(s) = kernel.service::<SystemService>() {
        out.insert("window_size".into(), serde_json::json!(s.window_size));
    }
    Value::Object(out)
}

/// Which optional queries this frame needs (panels that are closed are not queried).
#[derive(Debug, Clone, Copy, Default)]
pub struct Wants {
    pub assets: bool,
    pub presets: bool,
    pub quotes: bool,
    pub video: bool,
    pub recording: bool,
}

impl Snapshot {
    pub fn gather(kernel: &mut Kernel, specs: &Specs, wants: Wants) -> Self {
        let mut snap = Snapshot::default();
        if let Some(st) = kernel.service::<StateService>() {
            snap.view = st.view.clone();
            snap.effects = st.effects.clone();
        }
        if let Some(p) = kernel.service::<PaletteService>() {
            snap.palette = PaletteSnap {
                selection: p.selection.clone(),
                colors: p.colors(),
                computing: p.computing,
                adaptive_computed: !p.adaptive.is_empty(),
            };
        }
        snap.state = light_state(kernel);
        let mut query = |cmd: &str, wanted: bool| -> Value {
            if wanted && specs.has(cmd) {
                // With no parameters `recording_settings` only reports, so it is safe to poll.
                kernel.call(cmd, Value::Object(Default::default())).unwrap_or(Value::Null)
            } else {
                Value::Null
            }
        };
        snap.shader = query("shader_state", true);
        snap.menu = query("menu_state", true);
        snap.recording = query("recording_status", true);
        snap.recording_settings = query("recording_settings", wants.recording);
        snap.assets = query("list_assets", wants.assets);
        snap.presets = query("list_presets", wants.presets);
        snap.quotes = query("quote_state", wants.quotes);
        snap.video = query("video_status", wants.video);
        snap.audio = query("audio_status", wants.video);
        snap
    }

    /// Whether the overlay menu is shown, per the menu service.
    pub fn menu_visible(&self) -> Option<bool> {
        find(&self.menu, &["visible", "menu_visible", "overlay_menu_visible"]).and_then(Value::as_bool)
    }

    /// Recording status string (`stopped`, `recording`, `paused`), if a recorder exists.
    pub fn recording_status(&self) -> Option<String> {
        if self.recording.is_null() {
            return None;
        }
        let s = str_of(&self.recording, &["status", "state"]);
        Some(s.unwrap_or_else(|| {
            if bool_of(&self.recording, &["paused", "is_paused"], false) {
                "paused".into()
            } else if bool_of(&self.recording, &["recording", "is_recording", "active"], false) {
                "recording".into()
            } else {
                "stopped".into()
            }
        }))
    }
}

// ---------------------------------------------------------------------------------------------
// Defensive JSON access: the optional services are written in parallel, so look a field up
// under several names, at the top level and one level down (`settings`, `status`, ...).
// ---------------------------------------------------------------------------------------------

/// The first of `keys` found at the top level of `v`, or else inside one of its object fields.
pub fn find<'a>(v: &'a Value, keys: &[&str]) -> Option<&'a Value> {
    let obj = v.as_object()?;
    for k in keys {
        if let Some(x) = obj.get(*k).filter(|x| !x.is_null()) {
            return Some(x);
        }
    }
    for nested in obj.values().filter_map(Value::as_object) {
        for k in keys {
            if let Some(x) = nested.get(*k).filter(|x| !x.is_null()) {
                return Some(x);
            }
        }
    }
    None
}

pub fn f64_of(v: &Value, keys: &[&str], default: f64) -> f64 {
    find(v, keys).and_then(|x| x.as_f64().or_else(|| x.as_bool().map(|b| b as i32 as f64))).unwrap_or(default)
}

pub fn i64_of(v: &Value, keys: &[&str], default: i64) -> i64 {
    find(v, keys).and_then(|x| x.as_i64().or_else(|| x.as_f64().map(|f| f.round() as i64))).unwrap_or(default)
}

pub fn bool_of(v: &Value, keys: &[&str], default: bool) -> bool {
    find(v, keys).and_then(|x| x.as_bool().or_else(|| x.as_f64().map(|f| f != 0.0))).unwrap_or(default)
}

pub fn str_of(v: &Value, keys: &[&str]) -> Option<String> {
    find(v, keys).and_then(|x| match x {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    })
}

/// `name` and `prefix + name`, the two spellings a setting key can have (`glow_radius` /
/// `quote_glow_radius`).
pub fn spellings(prefix: &str, name: &str) -> [String; 2] {
    [name.to_owned(), format!("{prefix}{name}")]
}

/// File name of a path (`a/b/c.mp4` -> `c.mp4`), for both separators.
pub fn basename(path: &str) -> &str {
    path.rsplit(['/', '\\']).next().unwrap_or(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use dither_kernel::json;

    #[test]
    fn find_looks_one_level_down_and_skips_nulls() {
        let v = json!({"a": null, "settings": {"a": 3, "b": true}, "c": "x"});
        assert_eq!(find(&v, &["a"]), Some(&json!(3)));
        assert_eq!(i64_of(&v, &["zz", "a"], 0), 3);
        assert!(bool_of(&v, &["b"], false));
        assert_eq!(str_of(&v, &["c"]).as_deref(), Some("x"));
        assert_eq!(f64_of(&Value::Null, &["a"], 1.5), 1.5);
    }

    #[test]
    fn specs_resolve_params_and_enums() {
        let mut specs = Specs::default();
        specs.insert(
            CommandSpec::new("recording", "").arg("action", json!({"type": "string", "enum": ["start", "stop"]})),
        );
        specs.insert(CommandSpec::new("quote_settings", "").param("quote_glow_radius", json!({"type": "integer"})));
        assert!(specs.has_action("recording", "start"));
        assert!(!specs.has_action("recording", "pause"));
        assert!(!specs.has_action("video_control", "play"));
        let names = spellings("quote_", "glow_radius");
        let cands: Vec<&str> = names.iter().map(String::as_str).collect();
        assert_eq!(specs.pick("quote_settings", &cands), Some("quote_glow_radius"));
        assert_eq!(specs.choices("recording", "action"), vec!["start", "stop"]);
    }

    #[test]
    fn recording_status_falls_back_to_flags() {
        let mut s = Snapshot::default();
        assert_eq!(s.recording_status(), None);
        s.recording = json!({"is_recording": true});
        assert_eq!(s.recording_status().as_deref(), Some("recording"));
        s.recording = json!({"status": "paused"});
        assert_eq!(s.recording_status().as_deref(), Some("paused"));
    }

    #[test]
    fn basename_handles_both_separators() {
        assert_eq!(basename("a/b\\c.mp4"), "c.mp4");
        assert_eq!(basename("x"), "x");
    }
}
