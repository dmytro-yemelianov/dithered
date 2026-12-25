//! Keybindings (Python `config.keybindings` + `ControlsManager`): the actions a key can
//! trigger, the default bindings, key combos in the Python syntax and conflict checks.
//!
//! Pure logic. The `keymap` service (`services/keymap.rs`) owns the live bindings and saves
//! them; `input.rs` dispatches key presses through them.
//!
//! - An action has a stable id: the Python action strings where they existed (`toggle_ui`,
//!   `effect_toggle:pillow`, `preset_apply:VHS Tape`). It runs one kernel command with fixed
//!   parameters.
//! - A combo is written `"CTRL+SHIFT+ALT+SUPER+KEY"`, case-insensitive. Key names are the
//!   Python ones (`F1`, `SPACE`, `COMMA`, `PERIOD`, `ESCAPE`, `HOME`, `NUMBER_0` or `0`, `MINUS`,
//!   `EQUAL`, `ENTER`, `PAGE_UP`, ...) and egui's (`PageUp`, `Questionmark`, `,`).
//! - Modifiers must match exactly, as in Python: `SHIFT+Q` does not fire `Q`. `CTRL` is the
//!   Control key on every platform. `SUPER` is Cmd on macOS; egui does not report the
//!   Windows/Super key on other platforms, so `SUPER` combos only fire on macOS.

use std::collections::BTreeMap;
use std::fmt;
use std::str::FromStr;

use dither_kernel::{json, Value};
use eframe::egui::{Key, Modifiers};

/// A key with exact modifiers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Combo {
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
    /// Cmd on macOS.
    pub super_key: bool,
    pub key: Key,
}

impl Combo {
    pub const fn new(key: Key) -> Self {
        Self { ctrl: false, shift: false, alt: false, super_key: false, key }
    }

    pub const fn ctrl(key: Key) -> Self {
        Self { ctrl: true, ..Self::new(key) }
    }

    pub const fn shift(key: Key) -> Self {
        Self { shift: true, ..Self::new(key) }
    }

    /// The combo of a key event.
    pub fn from_event(modifiers: Modifiers, key: Key) -> Self {
        Self { ctrl: modifiers.ctrl, shift: modifiers.shift, alt: modifiers.alt, super_key: modifiers.mac_cmd, key }
    }

    /// Exact-modifier match.
    pub fn matches(&self, modifiers: Modifiers, key: Key) -> bool {
        *self == Self::from_event(modifiers, key)
    }

    pub fn has_modifiers(&self) -> bool {
        self.ctrl || self.shift || self.alt || self.super_key
    }

    pub fn parse(text: &str) -> Result<Self, String> {
        text.parse()
    }
}

impl fmt::Display for Combo {
    /// The canonical spelling: `CTRL+SHIFT+ALT+SUPER+KEY`.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (on, name) in [(self.ctrl, "CTRL+"), (self.shift, "SHIFT+"), (self.alt, "ALT+"), (self.super_key, "SUPER+")]
        {
            if on {
                f.write_str(name)?;
            }
        }
        f.write_str(&key_name(self.key))
    }
}

impl FromStr for Combo {
    type Err = String;

    fn from_str(text: &str) -> Result<Self, String> {
        let trimmed = text.trim();
        if trimmed.is_empty() {
            return Err("empty key combo".into());
        }
        // A trailing '+' is the Plus key: "+", "CTRL++".
        let spelled = if trimmed == "+" {
            "PLUS".to_owned()
        } else if let Some(head) = trimmed.strip_suffix("++") {
            format!("{head}+PLUS")
        } else {
            trimmed.to_owned()
        };
        let (mut ctrl, mut shift, mut alt, mut super_key, mut key) = (false, false, false, false, None);
        for part in spelled.split('+').map(str::trim) {
            if part.is_empty() {
                return Err(format!("'{text}': empty part"));
            }
            match part.to_ascii_uppercase().as_str() {
                "CTRL" | "CONTROL" | "CTL" => ctrl = true,
                "SHIFT" => shift = true,
                "ALT" | "OPTION" | "OPT" => alt = true,
                "SUPER" | "CMD" | "COMMAND" | "META" | "WIN" | "WINDOWS" => super_key = true,
                _ => {
                    let k = parse_key(part).ok_or_else(|| format!("'{text}': unknown key '{part}'"))?;
                    if key.replace(k).is_some() {
                        return Err(format!("'{text}': more than one key"));
                    }
                }
            }
        }
        let key = key.ok_or_else(|| format!("'{text}': no key, only modifiers"))?;
        Ok(Self { ctrl, shift, alt, super_key, key })
    }
}

/// Canonical upper-case key name: egui's name in SCREAMING_SNAKE (`PageUp` -> `PAGE_UP`),
/// digits as `0`..`9` and `EQUAL` for `=` (the Python names).
pub fn key_name(key: Key) -> String {
    if key == Key::Equals {
        return "EQUAL".into();
    }
    let mut out = String::new();
    let mut prev_lower = false;
    for c in key.name().chars() {
        if c.is_ascii_uppercase() && prev_lower {
            out.push('_');
        }
        prev_lower = c.is_ascii_lowercase();
        out.push(c.to_ascii_uppercase());
    }
    out
}

/// A key name: a single character (`a`, `1`, `,`), a canonical name, egui's name or an alias.
fn parse_key(token: &str) -> Option<Key> {
    let mut chars = token.chars();
    if let (Some(c), None) = (chars.next(), chars.next()) {
        return Key::from_name(&c.to_string());
    }
    let norm: String =
        token.chars().filter(|c| !matches!(c, '_' | '-' | ' ')).map(|c| c.to_ascii_uppercase()).collect();
    for prefix in ["NUMBER", "NUMPAD", "DIGIT", "NUM", "KP"] {
        if let Some(d) = norm.strip_prefix(prefix).filter(|d| d.len() == 1 && d.as_bytes()[0].is_ascii_digit()) {
            return Key::from_name(d);
        }
    }
    let alias = match norm.as_str() {
        "ESC" => Some(Key::Escape),
        "RETURN" => Some(Key::Enter),
        "EQUALS" => Some(Key::Equals),
        "DEL" => Some(Key::Delete),
        "INS" => Some(Key::Insert),
        "PGUP" => Some(Key::PageUp),
        "PGDN" | "PGDOWN" => Some(Key::PageDown),
        "SPACEBAR" => Some(Key::Space),
        "ARROWUP" => Some(Key::ArrowUp),
        "ARROWDOWN" => Some(Key::ArrowDown),
        "ARROWLEFT" => Some(Key::ArrowLeft),
        "ARROWRIGHT" => Some(Key::ArrowRight),
        "LEFTBRACKET" | "BRACKETLEFT" => Some(Key::OpenBracket),
        "RIGHTBRACKET" | "BRACKETRIGHT" => Some(Key::CloseBracket),
        "GRAVE" | "GRAVEACCENT" | "BACKQUOTE" => Some(Key::Backtick),
        "APOSTROPHE" => Some(Key::Quote),
        _ => None,
    };
    alias.or_else(|| Key::ALL.iter().copied().find(|k| key_name(*k).replace('_', "") == norm))
}

/// Combos as their canonical strings.
pub fn format_all(combos: &[Combo]) -> Vec<String> {
    combos.iter().map(Combo::to_string).collect()
}

/// Keys handled outside the keymap, under any modifiers: pan and zoom are polled while held
/// (Shift and Ctrl change the speed) and the overlay menu keys work while it is shown. Binding
/// one of them to an action is a conflict.
pub const FIXED: [(Key, &str); 14] = [
    (Key::W, "Pan (W A S D, arrows)"),
    (Key::A, "Pan (W A S D, arrows)"),
    (Key::S, "Pan (W A S D, arrows)"),
    (Key::D, "Pan (W A S D, arrows)"),
    (Key::ArrowUp, "Pan (W A S D, arrows)"),
    (Key::ArrowDown, "Pan (W A S D, arrows)"),
    (Key::ArrowLeft, "Pan (W A S D, arrows)"),
    (Key::ArrowRight, "Pan (W A S D, arrows)"),
    (Key::Minus, "Zoom out (-)"),
    (Key::Equals, "Zoom in (=, +)"),
    (Key::Plus, "Zoom in (=, +)"),
    (Key::PageUp, "Overlay menu: move the selection"),
    (Key::PageDown, "Overlay menu: move the selection"),
    (Key::Enter, "Overlay menu: activate the selected item"),
];

/// What a fixed key does, if `combo` uses one.
pub fn fixed_use(combo: &Combo) -> Option<&'static str> {
    FIXED.iter().find(|(k, _)| *k == combo.key).map(|(_, what)| *what)
}

/// Something a key can trigger: one kernel command with fixed parameters.
#[derive(Debug, Clone, PartialEq)]
pub struct Action {
    pub id: String,
    pub label: String,
    pub command: &'static str,
    pub params: Value,
    pub defaults: Vec<Combo>,
}

/// The presets on Ctrl+1..Ctrl+9 and Ctrl+0.
pub const PRESET_KEYS: [(Key, &str); 10] = [
    (Key::Num1, "Classic CRT TV"),
    (Key::Num2, "VHS Tape"),
    (Key::Num3, "Arcade Machine"),
    (Key::Num4, "Old Computer Monitor"),
    (Key::Num5, "Broken TV"),
    (Key::Num6, "Retro Gaming"),
    (Key::Num7, "Security Camera"),
    (Key::Num8, "Oscilloscope"),
    (Key::Num9, "Analog Glitch"),
    (Key::Num0, "Clean"),
];

fn push(v: &mut Vec<Action>, id: &str, label: &str, command: &'static str, params: Value, defaults: &[Combo]) {
    if v.iter().any(|a| a.id == id) {
        return;
    }
    v.push(Action { id: id.to_owned(), label: label.to_owned(), command, params, defaults: defaults.to_vec() });
}

/// Every action, in display order: the default bindings first (spec §2.2, the Python order),
/// then the actions with no default key (the other presets and effects, the overlay menu).
pub fn catalog() -> Vec<Action> {
    use Key::*;
    let none = json!({});
    let key = Combo::new;
    let effect = |n: &str| json!({"name": n});
    let mut v = Vec::new();
    let a = &mut v;
    push(a, "quit", "Quit", "quit", none.clone(), &[key(Q), key(Escape)]);
    push(a, "toggle_ui", "Show or hide the interface", "toggle_ui", none.clone(), &[key(F1)]);
    push(a, "display_toggle:quote", "Show or hide the quote strip", "toggle_quotes", none.clone(), &[key(F2)]);
    push(a, "toggle_dither_mode", "Next dithering algorithm", "cycle_dither_mode", none.clone(), &[key(Space)]);
    push(a, "toggle_palette_mode", "Next palette mode", "cycle_palette_mode", none.clone(), &[key(P)]);
    push(
        a,
        "adaptive_palette",
        "Calculate the adaptive palette from the image",
        "calculate_adaptive_palette",
        none.clone(),
        &[Combo::shift(P)],
    );
    push(
        a,
        "pattern_navigation:prev",
        "Previous pattern (Pattern-based mode)",
        "cycle_pattern",
        json!({"step": -1}),
        &[key(Comma)],
    );
    push(
        a,
        "pattern_navigation:next",
        "Next pattern (Pattern-based mode)",
        "cycle_pattern",
        json!({"step": 1}),
        &[key(Period)],
    );
    push(a, "asset_navigation:next", "Next asset", "navigate_assets", json!({"direction": "next"}), &[key(N)]);
    push(a, "asset_navigation:prev", "Previous asset", "navigate_assets", json!({"direction": "prev"}), &[key(B)]);
    push(a, "asset_navigation:random", "Random asset", "navigate_assets", json!({"direction": "random"}), &[key(M)]);
    push(
        a,
        "load_default_image",
        "Load the default image (lisa.jpg)",
        "load_asset",
        json!({"name": "lisa.jpg"}),
        &[key(R)],
    );
    push(a, "effect_toggle:old_screen", "Screen effects on/off", "toggle_effect", effect("old_screen"), &[key(F3)]);
    push(
        a,
        "effect_toggle:scanlines",
        "Cycle scanlines: Off, Light, Intensive",
        "cycle_scanlines",
        none.clone(),
        &[key(F4)],
    );
    push(a, "effect_toggle:pillow", "Pillow distortion on/off", "toggle_effect", effect("pillow"), &[key(F5)]);
    push(a, "effect_toggle:vignette", "Vignette on/off", "toggle_effect", effect("vignette"), &[key(F6)]);
    push(a, "effect_toggle:glass", "Glass on/off", "toggle_effect", effect("glass"), &[key(F7)]);
    push(a, "recording_control:toggle", "Start / stop recording", "recording", json!({"action": "toggle"}), &[key(F8)]);
    push(
        a,
        "recording_control:pause",
        "Pause / resume recording",
        "recording",
        json!({"action": "toggle_pause"}),
        &[key(F9)],
    );
    push(a, "effect_toggle:afterglow", "Afterglow on/off", "toggle_effect", effect("afterglow"), &[key(F10)]);
    push(
        a,
        "effect_toggle:wiggling",
        "Analog wiggling on/off",
        "toggle_effect",
        effect("wiggling"),
        &[Combo::shift(F10)],
    );
    push(a, "fullscreen_toggle", "Fullscreen", "toggle_fullscreen", none.clone(), &[key(F11)]);
    push(
        a,
        "effect_toggle:pixel_separation",
        "Cycle pixel separation modes",
        "cycle_pixel_separation",
        none.clone(),
        &[key(F12)],
    );
    push(
        a,
        "video_control:toggle_playback",
        "Video play / pause",
        "video_control",
        json!({"action": "toggle"}),
        &[key(V)],
    );
    push(
        a,
        "video_control:toggle_loop",
        "Video loop on/off",
        "video_control",
        json!({"action": "toggle_loop"}),
        &[key(L)],
    );
    push(a, "video_control:restart", "Restart the video", "video_control", json!({"action": "restart"}), &[key(Home)]);
    push(a, "reset_view", "Reset zoom and pan", "reset_view", none.clone(), &[key(Num0)]);
    for (k, name) in PRESET_KEYS {
        push(
            a,
            &format!("preset_apply:{name}"),
            &format!("Preset: {name}"),
            "apply_preset",
            json!({"name": name}),
            &[Combo::ctrl(k)],
        );
    }
    // No default key.
    push(a, "toggle_menu", "Show or hide the overlay menu", "menu_toggle", none, &[]);
    for name in dither_core::presets::names() {
        push(
            a,
            &format!("preset_apply:{name}"),
            &format!("Preset: {name}"),
            "apply_preset",
            json!({"name": name}),
            &[],
        );
    }
    for name in dither_core::EffectsState::effect_names() {
        let label = format!("{} on/off", sentence(&name));
        push(a, &format!("effect_toggle:{name}"), &label, "toggle_effect", effect(&name), &[]);
    }
    v
}

/// `chromatic_aberration` -> `Chromatic aberration`.
fn sentence(snake: &str) -> String {
    let words = snake.replace('_', " ");
    let mut c = words.chars();
    c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default()
}

/// A combo that is already in use, by another action or a fixed key.
#[derive(Debug, Clone, PartialEq)]
pub struct Conflict {
    pub combo: Combo,
    pub with: Holder,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Holder {
    Action { id: String, label: String },
    Fixed(&'static str),
}

impl Conflict {
    /// `{"combo", "action" (null for a fixed key), "label", "fixed"}`.
    pub fn to_json(&self) -> Value {
        match &self.with {
            Holder::Action { id, label } => {
                json!({"combo": self.combo.to_string(), "action": id, "label": label, "fixed": false})
            }
            Holder::Fixed(what) => {
                json!({"combo": self.combo.to_string(), "action": Value::Null, "label": what, "fixed": true})
            }
        }
    }

    pub fn describe(&self) -> String {
        match &self.with {
            Holder::Action { label, .. } => format!("{} is bound to '{label}'", self.combo),
            Holder::Fixed(what) => format!("{} is a fixed key ({what})", self.combo),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum SetError {
    UnknownAction(String),
    Conflicts(Vec<Conflict>),
}

impl fmt::Display for SetError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SetError::UnknownAction(id) => write!(f, "Unknown action '{id}'"),
            SetError::Conflicts(c) => {
                let parts: Vec<String> = c.iter().map(Conflict::describe).collect();
                write!(f, "{}", parts.join("; "))
            }
        }
    }
}

/// The current bindings: every action of [`catalog`] with its combos.
#[derive(Debug, Clone)]
pub struct Keymap {
    actions: Vec<Action>,
    keys: Vec<Vec<Combo>>,
}

impl Default for Keymap {
    /// The default bindings.
    fn default() -> Self {
        let actions = catalog();
        let keys = actions.iter().map(|a| a.defaults.clone()).collect();
        Self { actions, keys }
    }
}

fn dedup(combos: &[Combo]) -> Vec<Combo> {
    let mut out: Vec<Combo> = Vec::with_capacity(combos.len());
    for c in combos {
        if !out.contains(c) {
            out.push(*c);
        }
    }
    out
}

fn same_set(a: &[Combo], b: &[Combo]) -> bool {
    a.len() == b.len() && a.iter().all(|c| b.contains(c))
}

impl Keymap {
    pub fn actions(&self) -> &[Action] {
        &self.actions
    }

    /// Actions with their current combos, in display order.
    pub fn iter(&self) -> impl Iterator<Item = (&Action, &[Combo])> {
        self.actions.iter().zip(self.keys.iter().map(Vec::as_slice))
    }

    fn index(&self, id: &str) -> Option<usize> {
        self.actions.iter().position(|a| a.id == id)
    }

    pub fn action(&self, id: &str) -> Option<&Action> {
        self.index(id).map(|i| &self.actions[i])
    }

    pub fn keys(&self, id: &str) -> Option<&[Combo]> {
        self.index(id).map(|i| self.keys[i].as_slice())
    }

    /// Whether the action's combos differ from its defaults (order does not matter).
    pub fn is_modified(&self, id: &str) -> bool {
        self.index(id).is_some_and(|i| !same_set(&self.keys[i], &self.actions[i].defaults))
    }

    /// The action a key press runs: the first in display order whose combo matches exactly.
    pub fn lookup(&self, modifiers: Modifiers, key: Key) -> Option<&Action> {
        self.iter().find(|(_, keys)| keys.iter().any(|c| c.matches(modifiers, key))).map(|(a, _)| a)
    }

    /// What binding `combos` to `id` would collide with: other actions' combos and fixed keys.
    pub fn collisions(&self, id: &str, combos: &[Combo]) -> Vec<Conflict> {
        let mut out = Vec::new();
        for combo in dedup(combos) {
            for (a, keys) in self.iter().filter(|(a, _)| a.id != id) {
                if keys.contains(&combo) {
                    out.push(Conflict { combo, with: Holder::Action { id: a.id.clone(), label: a.label.clone() } });
                }
            }
            if let Some(what) = fixed_use(&combo) {
                out.push(Conflict { combo, with: Holder::Fixed(what) });
            }
        }
        out
    }

    /// The current conflicts of one action's combos.
    pub fn conflicts_of(&self, id: &str) -> Vec<Conflict> {
        self.keys(id).map(|keys| self.collisions(id, keys)).unwrap_or_default()
    }

    /// Every current conflict once: `(action, conflict)`, each pair of actions reported by the
    /// first of the two in display order.
    pub fn conflicts(&self) -> Vec<(String, Conflict)> {
        let mut out = Vec::new();
        for (i, a) in self.actions.iter().enumerate() {
            for c in self.conflicts_of(&a.id) {
                let later = match &c.with {
                    Holder::Action { id, .. } => self.index(id).is_some_and(|j| j > i),
                    Holder::Fixed(_) => true,
                };
                if later {
                    out.push((a.id.clone(), c));
                }
            }
        }
        out
    }

    /// Binds `combos` (duplicates dropped; empty unbinds). A combo already in use is refused,
    /// unless `force`, which takes it from the other actions (fixed keys are then allowed).
    /// Returns the actions that lost a combo.
    pub fn set(&mut self, id: &str, combos: &[Combo], force: bool) -> Result<Vec<String>, SetError> {
        let i = self.index(id).ok_or_else(|| SetError::UnknownAction(id.to_owned()))?;
        let combos = dedup(combos);
        let conflicts = self.collisions(id, &combos);
        if !conflicts.is_empty() && !force {
            return Err(SetError::Conflicts(conflicts));
        }
        let mut losers = Vec::new();
        for c in &conflicts {
            if let Holder::Action { id: other, .. } = &c.with {
                if let Some(j) = self.index(other) {
                    self.keys[j].retain(|k| *k != c.combo);
                    if !losers.contains(other) {
                        losers.push(other.clone());
                    }
                }
            }
        }
        self.keys[i] = combos;
        Ok(losers)
    }

    /// Restores the defaults of one action, or of every action. Returns the actions that changed.
    pub fn reset(&mut self, id: Option<&str>) -> Result<Vec<String>, SetError> {
        let range = match id {
            Some(id) => {
                let i = self.index(id).ok_or_else(|| SetError::UnknownAction(id.to_owned()))?;
                i..i + 1
            }
            None => 0..self.actions.len(),
        };
        let mut changed = Vec::new();
        for i in range {
            if !same_set(&self.keys[i], &self.actions[i].defaults) {
                self.keys[i] = self.actions[i].defaults.clone();
                changed.push(self.actions[i].id.clone());
            }
        }
        Ok(changed)
    }

    /// The actions whose combos differ from the defaults: what gets saved. An empty list means
    /// "unbound".
    pub fn overrides(&self) -> BTreeMap<String, Vec<String>> {
        self.iter()
            .filter(|(a, keys)| !same_set(keys, &a.defaults))
            .map(|(a, keys)| (a.id.clone(), format_all(keys)))
            .collect()
    }

    /// Applies a saved `keybindings` section (`action -> [combo, ...]`; a single string is
    /// accepted too). Conflicts are allowed (they are reported, not refused). Unknown actions
    /// and unreadable combos are skipped; an action none of whose combos parse keeps its
    /// defaults. Returns warnings.
    pub fn apply_overrides(&mut self, section: &serde_json::Map<String, Value>) -> Vec<String> {
        let mut warnings = Vec::new();
        for (id, value) in section {
            let Some(i) = self.index(id) else {
                warnings.push(format!("unknown action '{id}' (kept in the file, ignored)"));
                continue;
            };
            let items: Vec<&Value> = match value {
                Value::Array(a) => a.iter().collect(),
                Value::String(_) => vec![value],
                _ => {
                    warnings.push(format!("{id}: expected a list of key combos, got {value}"));
                    continue;
                }
            };
            let mut combos = Vec::new();
            for item in &items {
                match item.as_str().map(Combo::parse) {
                    Some(Ok(c)) => combos.push(c),
                    Some(Err(e)) => warnings.push(format!("{id}: {e}")),
                    None => warnings.push(format!("{id}: {item} is not a string")),
                }
            }
            if combos.is_empty() && !items.is_empty() {
                warnings.push(format!("{id}: no usable key combo, keeping the default"));
                continue;
            }
            self.keys[i] = dedup(&combos);
        }
        warnings
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn c(s: &str) -> Combo {
        Combo::parse(s).unwrap_or_else(|e| panic!("{e}"))
    }

    #[test]
    fn parses_python_syntax_case_insensitively() {
        assert_eq!(c("CTRL+SHIFT+F10"), Combo { ctrl: true, shift: true, ..Combo::new(Key::F10) });
        assert_eq!(c("ctrl+shift+f10"), c("CTRL+SHIFT+F10"));
        assert_eq!(c(" Shift + p "), Combo::shift(Key::P));
        assert_eq!(c("alt+super+a"), Combo { alt: true, super_key: true, ..Combo::new(Key::A) });
        assert_eq!(c("CMD+Q"), Combo { super_key: true, ..Combo::new(Key::Q) });
        assert_eq!(c("control+1"), Combo::ctrl(Key::Num1));
        for (text, key) in [
            ("SPACE", Key::Space),
            ("COMMA", Key::Comma),
            ("PERIOD", Key::Period),
            ("ESCAPE", Key::Escape),
            ("esc", Key::Escape),
            ("HOME", Key::Home),
            ("NUMBER_0", Key::Num0),
            ("number_7", Key::Num7),
            ("0", Key::Num0),
            ("9", Key::Num9),
            ("MINUS", Key::Minus),
            ("-", Key::Minus),
            ("EQUAL", Key::Equals),
            ("EQUALS", Key::Equals),
            ("=", Key::Equals),
            ("ENTER", Key::Enter),
            ("RETURN", Key::Enter),
            ("PAGE_UP", Key::PageUp),
            ("PageDown", Key::PageDown),
            ("pageup", Key::PageUp),
            ("UP", Key::ArrowUp),
            ("ARROW_LEFT", Key::ArrowLeft),
            ("F1", Key::F1),
            ("f12", Key::F12),
            ("F35", Key::F35),
            ("TAB", Key::Tab),
            ("BACKSPACE", Key::Backspace),
            ("DELETE", Key::Delete),
            ("LEFT_BRACKET", Key::OpenBracket),
            ("OPEN_BRACKET", Key::OpenBracket),
            ("GRAVE", Key::Backtick),
            ("SLASH", Key::Slash),
            ("/", Key::Slash),
            ("Questionmark", Key::Questionmark),
            ("PLUS", Key::Plus),
            ("+", Key::Plus),
            ("q", Key::Q),
        ] {
            assert_eq!(c(text), Combo::new(key), "{text}");
        }
        assert_eq!(c("CTRL++"), Combo::ctrl(Key::Plus));
        assert_eq!(c("CTRL+-"), Combo::ctrl(Key::Minus));
    }

    #[test]
    fn rejects_bad_combos() {
        for bad in ["", "  ", "CTRL", "CTRL+SHIFT", "CTRL+FOO", "A+B", "CTRL++P", "F99", "HYPER+A", "CTRL+"] {
            assert!(Combo::parse(bad).is_err(), "{bad:?} should not parse");
        }
        assert!(Combo::parse("CTRL+FOO").unwrap_err().contains("unknown key 'FOO'"));
        assert!(Combo::parse("A+B").unwrap_err().contains("more than one key"));
    }

    #[test]
    fn formats_canonically_and_round_trips_every_key() {
        assert_eq!(c("shift+ctrl+alt+super+page_up").to_string(), "CTRL+SHIFT+ALT+SUPER+PAGE_UP");
        assert_eq!(c("number_0").to_string(), "0");
        assert_eq!(c("=").to_string(), "EQUAL");
        assert_eq!(c("Up").to_string(), "UP");
        assert_eq!(c("escape").to_string(), "ESCAPE");
        assert_eq!(Combo::ctrl(Key::Num1).to_string(), "CTRL+1");
        let mut names = std::collections::HashSet::new();
        for &key in Key::ALL {
            assert!(names.insert(key_name(key)), "duplicate name {}", key_name(key));
            for mods in 0..16u8 {
                let combo = Combo {
                    ctrl: mods & 1 != 0,
                    shift: mods & 2 != 0,
                    alt: mods & 4 != 0,
                    super_key: mods & 8 != 0,
                    key,
                };
                let text = combo.to_string();
                assert_eq!(Combo::parse(&text), Ok(combo), "{text}");
                assert_eq!(Combo::parse(&text.to_lowercase()), Ok(combo), "{text} lower-case");
            }
        }
    }

    #[test]
    fn matching_needs_exact_modifiers() {
        let shift_p = Combo::shift(Key::P);
        assert!(shift_p.matches(Modifiers::SHIFT, Key::P));
        assert!(!shift_p.matches(Modifiers::NONE, Key::P));
        assert!(!shift_p.matches(Modifiers::SHIFT | Modifiers::CTRL, Key::P));
        let mac_cmd = Modifiers { mac_cmd: true, command: true, ..Modifiers::NONE };
        assert!(c("SUPER+Q").matches(mac_cmd, Key::Q));
        assert!(!c("Q").matches(mac_cmd, Key::Q));
        // `command` alone (Ctrl on Windows/Linux) is Ctrl, not Super.
        let win_ctrl = Modifiers { ctrl: true, command: true, ..Modifiers::NONE };
        assert!(c("CTRL+1").matches(win_ctrl, Key::Num1));
        let km = Keymap::default();
        assert_eq!(km.lookup(Modifiers::NONE, Key::P).map(|a| a.id.as_str()), Some("toggle_palette_mode"));
        assert_eq!(km.lookup(Modifiers::SHIFT, Key::P).map(|a| a.id.as_str()), Some("adaptive_palette"));
        assert_eq!(km.lookup(Modifiers::SHIFT, Key::Q), None);
        assert_eq!(km.lookup(Modifiers::NONE, Key::Num0).map(|a| a.id.as_str()), Some("reset_view"));
        assert_eq!(km.lookup(Modifiers::CTRL, Key::Num0).map(|a| a.id.as_str()), Some("preset_apply:Clean"));
    }

    /// The defaults are exactly the table `input.rs` had before bindings became editable.
    #[test]
    fn defaults_are_the_previous_table() {
        let none = Modifiers::NONE;
        let effect = |n: &str| json!({"name": n});
        let mut expected: Vec<(Modifiers, Key, &str, Value)> = vec![
            (none, Key::Q, "quit", json!({})),
            (none, Key::Escape, "quit", json!({})),
            (none, Key::F1, "toggle_ui", json!({})),
            (none, Key::F2, "toggle_quotes", json!({})),
            (none, Key::Space, "cycle_dither_mode", json!({})),
            (none, Key::P, "cycle_palette_mode", json!({})),
            (Modifiers::SHIFT, Key::P, "calculate_adaptive_palette", json!({})),
            (none, Key::Comma, "cycle_pattern", json!({"step": -1})),
            (none, Key::Period, "cycle_pattern", json!({"step": 1})),
            (none, Key::N, "navigate_assets", json!({"direction": "next"})),
            (none, Key::B, "navigate_assets", json!({"direction": "prev"})),
            (none, Key::M, "navigate_assets", json!({"direction": "random"})),
            (none, Key::R, "load_asset", json!({"name": "lisa.jpg"})),
            (none, Key::F3, "toggle_effect", effect("old_screen")),
            (none, Key::F4, "cycle_scanlines", json!({})),
            (none, Key::F5, "toggle_effect", effect("pillow")),
            (none, Key::F6, "toggle_effect", effect("vignette")),
            (none, Key::F7, "toggle_effect", effect("glass")),
            (none, Key::F8, "recording", json!({"action": "toggle"})),
            (none, Key::F9, "recording", json!({"action": "toggle_pause"})),
            (none, Key::F10, "toggle_effect", effect("afterglow")),
            (Modifiers::SHIFT, Key::F10, "toggle_effect", effect("wiggling")),
            (none, Key::F11, "toggle_fullscreen", json!({})),
            (none, Key::F12, "cycle_pixel_separation", json!({})),
            (none, Key::V, "video_control", json!({"action": "toggle"})),
            (none, Key::L, "video_control", json!({"action": "toggle_loop"})),
            (none, Key::Home, "video_control", json!({"action": "restart"})),
            (none, Key::Num0, "reset_view", json!({})),
        ];
        for (key, name) in PRESET_KEYS {
            expected.push((Modifiers::CTRL, key, "apply_preset", json!({"name": name})));
        }
        let km = Keymap::default();
        let actual: Vec<(Modifiers, Key, &str, Value)> = km
            .iter()
            .flat_map(|(a, keys)| {
                keys.iter().map(move |k| {
                    let mods = Modifiers { ctrl: k.ctrl, shift: k.shift, alt: k.alt, ..Modifiers::NONE };
                    (mods, k.key, a.command, a.params.clone())
                })
            })
            .collect();
        assert_eq!(actual, expected);
        for (mods, key, command, params) in &expected {
            let a = km.lookup(*mods, *key).unwrap_or_else(|| panic!("{key:?} unbound"));
            assert_eq!((a.command, &a.params), (*command, params));
        }
        assert!(km.overrides().is_empty());
        assert!(km.conflicts().is_empty(), "{:?}", km.conflicts());
    }

    #[test]
    fn action_ids_follow_python_and_are_unique() {
        let km = Keymap::default();
        let ids: Vec<&str> = km.actions().iter().map(|a| a.id.as_str()).collect();
        let unique: std::collections::HashSet<&&str> = ids.iter().collect();
        assert_eq!(unique.len(), ids.len());
        for id in [
            "quit",
            "toggle_ui",
            "display_toggle:quote",
            "toggle_dither_mode",
            "adaptive_palette",
            "pattern_navigation:prev",
            "asset_navigation:random",
            "load_default_image",
            "effect_toggle:pillow",
            "effect_toggle:scanlines",
            "recording_control:pause",
            "fullscreen_toggle",
            "video_control:toggle_playback",
            "preset_apply:VHS Tape",
            "reset_view",
        ] {
            assert!(ids.contains(&id), "{id}");
        }
        // Every preset and every effect can be bound, even without a default key.
        for name in dither_core::presets::names() {
            assert!(ids.contains(&format!("preset_apply:{name}").as_str()), "{name}");
        }
        for name in dither_core::EffectsState::effect_names() {
            assert!(ids.contains(&format!("effect_toggle:{name}").as_str()), "{name}");
        }
        // The preset hotkeys agree with the presets' own `hotkey` fields.
        for p in dither_core::presets::all() {
            let keys = km.keys(&format!("preset_apply:{}", p.name)).unwrap();
            assert_eq!(keys.first().map(Combo::to_string), p.hotkey.clone(), "{}", p.name);
        }
    }

    #[test]
    fn set_refuses_conflicts_unless_forced() {
        let mut km = Keymap::default();
        // F5 belongs to pillow.
        let err = km.set("effect_toggle:glass", &[c("F5")], false).unwrap_err();
        let SetError::Conflicts(conflicts) = &err else { panic!("{err:?}") };
        assert_eq!(conflicts.len(), 1);
        assert_eq!(
            conflicts[0].with,
            Holder::Action { id: "effect_toggle:pillow".into(), label: "Pillow distortion on/off".into() }
        );
        assert_eq!(err.to_string(), "F5 is bound to 'Pillow distortion on/off'");
        assert_eq!(conflicts[0].to_json()["action"], "effect_toggle:pillow");
        assert_eq!(km.keys("effect_toggle:glass"), Some(&[c("F7")][..]), "refused: unchanged");

        // A fixed key (pan) is a conflict under any modifiers.
        let err = km.set("toggle_ui", &[c("CTRL+S")], false).unwrap_err();
        assert_eq!(err.to_string(), "CTRL+S is a fixed key (Pan (W A S D, arrows))");

        // Forced: pillow loses F5, glass gets it.
        let losers = km.set("effect_toggle:glass", &[c("F5"), c("F7"), c("f5")], true).unwrap();
        assert_eq!(losers, vec!["effect_toggle:pillow".to_string()]);
        assert_eq!(km.keys("effect_toggle:glass"), Some(&[c("F5"), c("F7")][..]));
        assert_eq!(km.keys("effect_toggle:pillow"), Some(&[][..]));
        assert_eq!(km.lookup(Modifiers::NONE, Key::F5).map(|a| a.id.as_str()), Some("effect_toggle:glass"));
        assert!(km.conflicts().is_empty());

        // Rebinding to its own key is not a conflict; unknown actions are refused.
        assert!(km.set("toggle_ui", &[c("F1"), c("CTRL+U")], false).is_ok());
        assert_eq!(km.set("nope", &[], false), Err(SetError::UnknownAction("nope".into())));
    }

    #[test]
    fn overrides_reset_and_reload() {
        let mut km = Keymap::default();
        km.set("toggle_ui", &[c("CTRL+U")], false).unwrap();
        km.set("quit", &[], false).unwrap();
        // Same set as the default in another order: not an override.
        km.set("asset_navigation:next", &[c("N")], false).unwrap();
        km.set("toggle_menu", &[c("CTRL+M")], false).unwrap();
        let o = km.overrides();
        assert_eq!(o.len(), 3, "{o:?}");
        assert_eq!(o["toggle_ui"], vec!["CTRL+U"]);
        assert_eq!(o["quit"], Vec::<String>::new());
        assert_eq!(o["toggle_menu"], vec!["CTRL+M"]);
        assert!(km.is_modified("quit") && !km.is_modified("asset_navigation:next"));

        // What is saved loads back to the same bindings.
        let section: serde_json::Map<String, Value> = serde_json::from_value(json!(o)).unwrap();
        let mut again = Keymap::default();
        assert!(again.apply_overrides(&section).is_empty());
        assert_eq!(again.overrides(), o);
        assert_eq!(again.lookup(Modifiers::NONE, Key::Q), None);

        assert_eq!(km.reset(Some("quit")).unwrap(), vec!["quit".to_string()]);
        assert_eq!(km.keys("quit"), Some(&[c("Q"), c("ESCAPE")][..]));
        assert_eq!(km.reset(None).unwrap(), vec!["toggle_ui".to_string(), "toggle_menu".to_string()]);
        assert!(km.overrides().is_empty());
        assert!(km.reset(Some("nope")).is_err());
    }

    #[test]
    fn loading_tolerates_bad_entries_and_reports_conflicts() {
        let section: serde_json::Map<String, Value> = serde_json::from_value(json!({
            // The Python file had both spellings of 0; they are one key here.
            "reset_view": ["0", "NUMBER_0"],
            "toggle_ui": "ctrl+u",
            "quit": ["CTRL+NOPE"],
            "fullscreen_toggle": ["F5", "BAD"],
            "made_up": ["F1"],
            "load_default_image": 3,
        }))
        .unwrap();
        let mut km = Keymap::default();
        let warnings = km.apply_overrides(&section);
        assert_eq!(warnings.len(), 5, "{warnings:?}");
        assert_eq!(km.keys("reset_view"), Some(&[c("0")][..]));
        assert_eq!(km.keys("toggle_ui"), Some(&[c("CTRL+U")][..]));
        assert_eq!(km.keys("quit"), Some(&[c("Q"), c("ESCAPE")][..]), "nothing usable: defaults kept");
        assert_eq!(km.keys("fullscreen_toggle"), Some(&[c("F5")][..]));
        assert_eq!(km.keys("load_default_image"), Some(&[c("R")][..]));
        // F5 is now on pillow and fullscreen: reported once, by the earlier action.
        let all = km.conflicts();
        assert_eq!(all.len(), 1, "{all:?}");
        assert_eq!(all[0].0, "effect_toggle:pillow");
        assert_eq!(km.conflicts_of("fullscreen_toggle").len(), 1);
        assert_eq!(km.lookup(Modifiers::NONE, Key::F5).map(|a| a.id.as_str()), Some("effect_toggle:pillow"));
    }
}
