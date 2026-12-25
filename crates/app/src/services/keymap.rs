//! `keymap` service: the live keybindings (the actions and combos of `crate::keymap`), the
//! commands that edit them and their persistence.
//!
//! Only the actions that differ from the defaults are stored, as `action -> [combo, ...]`
//! (an empty list unbinds the action):
//! - native: the `keybindings` section of `dithergl.json`, next to where the settings were
//!   loaded from (the working directory). `save_settings` creates the file if it is missing,
//!   keeps every other key and refuses to overwrite a file it cannot parse. The Python shape
//!   with a nested `bindings` object is read and written in place.
//! - web: `localStorage["dithergl.keybindings"]`.
//!
//! Edits apply at once; `save_settings` keeps them for the next start.

use std::collections::BTreeMap;

use dither_kernel::{json, CommandSpec, Context, Error, Service, Value};

use crate::config::Config;
use crate::keymap::{fixed_use, format_all, Combo, Keymap, SetError, FIXED};

/// Where `save_settings` writes the overrides.
#[derive(Debug, Clone, PartialEq)]
pub enum Storage {
    #[cfg(not(target_arch = "wasm32"))]
    File(std::path::PathBuf),
    #[cfg(target_arch = "wasm32")]
    Browser,
    /// Nowhere: `save_settings` fails (tests).
    None,
}

/// The localStorage key of the web build.
pub const BROWSER_KEY: &str = "dithergl.keybindings";

impl Storage {
    pub fn describe(&self) -> String {
        match self {
            #[cfg(not(target_arch = "wasm32"))]
            Storage::File(path) => path.display().to_string(),
            #[cfg(target_arch = "wasm32")]
            Storage::Browser => format!("browser localStorage ({BROWSER_KEY})"),
            Storage::None => "nowhere (not saved)".into(),
        }
    }

    /// Writes the overrides; `known` are every action id, so entries for actions this
    /// version does not know survive in the file.
    fn save(&self, overrides: &BTreeMap<String, Vec<String>>, known: &[&str]) -> Result<(), String> {
        match self {
            #[cfg(not(target_arch = "wasm32"))]
            Storage::File(path) => save_file(path, overrides, known),
            #[cfg(target_arch = "wasm32")]
            Storage::Browser => {
                let _ = known;
                let storage = browser_storage().ok_or("localStorage is not available")?;
                let text = serde_json::to_string(overrides).map_err(|e| e.to_string())?;
                storage.set_item(BROWSER_KEY, &text).map_err(|e| format!("localStorage: {e:?}"))
            }
            Storage::None => {
                let _ = (overrides, known);
                Err("this instance has no settings storage".into())
            }
        }
    }
}

#[cfg(target_arch = "wasm32")]
fn browser_storage() -> Option<web_sys::Storage> {
    web_sys::window()?.local_storage().ok()?
}

/// The overrides saved by the web build.
#[cfg(target_arch = "wasm32")]
fn browser_load() -> serde_json::Map<String, Value> {
    let Some(text) = browser_storage().and_then(|s| s.get_item(BROWSER_KEY).ok().flatten()) else {
        return Default::default();
    };
    match serde_json::from_str::<Value>(&text) {
        Ok(Value::Object(map)) => map,
        _ => {
            log::warn!("keybindings: localStorage[{BROWSER_KEY}] is not a JSON object, ignored");
            Default::default()
        }
    }
}

/// Puts the overrides into the `keybindings` section of the JSON file at `path`, keeping the
/// rest of the file. Written to a temporary file in the same folder, then renamed over it.
#[cfg(not(target_arch = "wasm32"))]
pub fn save_file(
    path: &std::path::Path,
    overrides: &BTreeMap<String, Vec<String>>,
    known: &[&str],
) -> Result<(), String> {
    let shown = path.display();
    let mut root = match std::fs::read_to_string(path) {
        Ok(text) => {
            let text = text.trim_start_matches('\u{feff}');
            if text.trim().is_empty() {
                serde_json::Map::new()
            } else {
                match serde_json::from_str::<Value>(text) {
                    Ok(Value::Object(map)) => map,
                    Ok(_) => return Err(format!("{shown} is not a JSON object; not overwriting it")),
                    Err(e) => return Err(format!("{shown}: {e}; not overwriting it")),
                }
            }
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => serde_json::Map::new(),
        Err(e) => return Err(format!("{shown}: {e}")),
    };
    let Value::Object(section) = root.entry("keybindings").or_insert_with(|| json!({})) else {
        return Err(format!("{shown}: \"keybindings\" is not an object; not overwriting it"));
    };
    // The Python shape keeps the map under "bindings".
    let target = match section.get_mut("bindings") {
        Some(Value::Object(nested)) => nested,
        _ => section,
    };
    target.retain(|id, _| !known.contains(&id.as_str()));
    for (id, keys) in overrides {
        target.insert(id.clone(), json!(keys));
    }
    let mut text = serde_json::to_string_pretty(&Value::Object(root)).map_err(|e| e.to_string())?;
    text.push('\n');
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "dithergl.json".into());
    let tmp = path.with_file_name(format!(".{name}.tmp"));
    if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    std::fs::write(&tmp, text).map_err(|e| format!("{}: {e}", tmp.display()))?;
    std::fs::rename(&tmp, path).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        format!("{shown}: {e}")
    })
}

pub struct KeymapService {
    pub keymap: Keymap,
    /// Bumped on every change (including saves), so readers can cache what they derive.
    pub version: u64,
    /// The overrides as last loaded or saved, for the "unsaved changes" flag.
    saved: BTreeMap<String, Vec<String>>,
    storage: Storage,
}

impl KeymapService {
    /// The defaults with the saved overrides: the config file's `keybindings` section on the
    /// desktop, localStorage on the web.
    pub fn new(cfg: &Config) -> Self {
        #[cfg(not(target_arch = "wasm32"))]
        let (storage, section) = (Storage::File(cfg.config_path.clone()), cfg.keybindings.clone());
        #[cfg(target_arch = "wasm32")]
        let (storage, section) = {
            let mut section = cfg.keybindings.clone();
            section.extend(browser_load());
            (Storage::Browser, section)
        };
        Self::with_storage(storage, &section)
    }

    pub fn with_storage(storage: Storage, section: &serde_json::Map<String, Value>) -> Self {
        let mut keymap = Keymap::default();
        for w in keymap.apply_overrides(section) {
            log::warn!("keybindings: {w}");
        }
        let saved = keymap.overrides();
        if !saved.is_empty() {
            log::info!("keybindings: {} override(s) from {}", saved.len(), storage.describe());
        }
        Self { keymap, version: 0, saved, storage }
    }

    /// Whether the bindings differ from what was loaded or last saved.
    pub fn dirty(&self) -> bool {
        self.keymap.overrides() != self.saved
    }

    pub fn storage(&self) -> &Storage {
        &self.storage
    }

    /// The `keybindings` reply (every action, or only `only`).
    pub fn describe(&self, only: Option<&str>) -> Value {
        let km = &self.keymap;
        let actions: Vec<Value> = km
            .iter()
            .filter(|(a, _)| only.is_none_or(|id| a.id == id))
            .map(|(a, keys)| {
                json!({
                    "action": a.id,
                    "label": a.label,
                    "command": a.command,
                    "params": a.params,
                    "keys": format_all(keys),
                    "default_keys": format_all(&a.defaults),
                    "modified": km.is_modified(&a.id),
                    "conflicts": km.conflicts_of(&a.id).iter().map(|c| c.to_json()).collect::<Vec<_>>(),
                })
            })
            .collect();
        let conflicts: Vec<Value> = km
            .conflicts()
            .into_iter()
            .filter(|(id, _)| only.is_none_or(|o| o == id))
            .map(|(id, c)| {
                let mut v = c.to_json();
                v["with"] = v["action"].take();
                v["with_label"] = v["label"].take();
                v["action"] = json!(id);
                v["label"] = json!(km.action(&id).map(|a| a.label.as_str()).unwrap_or_default());
                v
            })
            .collect();
        let mut fixed: Vec<Value> = Vec::new();
        for (key, what) in FIXED {
            if let Some(entry) = fixed.iter_mut().find(|e| e["label"] == what) {
                if let Some(keys) = entry["keys"].as_array_mut() {
                    keys.push(json!(crate::keymap::key_name(key)));
                }
            } else {
                fixed.push(json!({"label": what, "keys": [crate::keymap::key_name(key)]}));
            }
        }
        json!({
            "actions": actions,
            "conflicts": conflicts,
            "dirty": self.dirty(),
            "storage": self.storage.describe(),
            "fixed": fixed,
        })
    }

    fn changed(&mut self, cx: &mut Context<'_>, actions: &[String]) {
        self.version += 1;
        cx.publish("keymap.changed", json!({"actions": actions}));
    }
}

fn conflict_error(e: SetError) -> Error {
    match e {
        SetError::UnknownAction(_) => Error::invalid(e.to_string()),
        SetError::Conflicts(ref list) => {
            let data = json!({"conflicts": list.iter().map(|c| c.to_json()).collect::<Vec<_>>()});
            let hint = if list.iter().all(|c| fixed_use(&c.combo).is_some()) {
                "force: true binds it anyway"
            } else {
                "force: true moves it to this action"
            };
            Error::invalid(format!("{e} ({hint})")).with_data(data)
        }
    }
}

impl Service for KeymapService {
    fn name(&self) -> &'static str {
        "keymap"
    }

    fn commands(&self) -> Vec<CommandSpec> {
        let ids: Vec<&str> = self.keymap.actions().iter().map(|a| a.id.as_str()).collect();
        let action = json!({"type": "string", "enum": ids});
        let keys = json!({
            "type": "array",
            "items": {"type": "string"},
            "description": "Key combos like \"F1\", \"SHIFT+P\", \"CTRL+SHIFT+ALT+SUPER+PAGE_UP\" (case-insensitive; SUPER is Cmd on macOS). Empty unbinds the action.",
        });
        vec![
            CommandSpec::new(
                "keybindings",
                "Every keyboard action with its label, the command and params it runs, its keys, its default keys, \
                 whether it was changed and its conflicts; plus all conflicts, unsaved changes ('dirty'), where \
                 save_settings writes and the fixed keys (pan, zoom, overlay menu).",
            )
            .param("action", action.clone())
            .read_only(),
            CommandSpec::new(
                "set_keybinding",
                "Bind an action to key combos (replacing its keys). A combo used by another action or a fixed key is \
                 refused with the conflicts in error.data, unless force is true, which moves it here. Applies at \
                 once; save_settings keeps it.",
            )
            .arg("action", action.clone())
            .arg("keys", keys)
            .param("force", json!({"type": "boolean", "default": false})),
            CommandSpec::new(
                "reset_keybindings",
                "Restore the default keys of one action, or of every action when 'action' is omitted.",
            )
            .param("action", action),
            CommandSpec::new(
                "save_settings",
                "Save the changed keybindings: the 'keybindings' section of dithergl.json on the desktop (other keys \
                 are kept), localStorage in the browser.",
            ),
        ]
    }

    fn handle(&mut self, cx: &mut Context<'_>, method: &str, p: Value) -> Result<Value, Error> {
        match method {
            "keybindings" => Ok(self.describe(p["action"].as_str())),
            "set_keybinding" => {
                let id = p["action"].as_str().unwrap_or_default().to_owned();
                let force = p["force"].as_bool().unwrap_or(false);
                let mut combos = Vec::new();
                let mut invalid = Vec::new();
                for item in p["keys"].as_array().into_iter().flatten() {
                    match item.as_str().map(Combo::parse) {
                        Some(Ok(c)) => combos.push(c),
                        Some(Err(e)) => invalid.push(json!({"key": item, "error": e})),
                        None => invalid.push(json!({"key": item, "error": "not a string"})),
                    }
                }
                if let Some(first) = invalid.first() {
                    let msg = format!("Invalid key combo: {}", first["error"].as_str().unwrap_or_default());
                    return Err(Error::invalid(msg).with_data(json!({"invalid": invalid})));
                }
                let losers = self.keymap.set(&id, &combos, force).map_err(conflict_error)?;
                let mut touched = vec![id.clone()];
                touched.extend(losers.iter().cloned());
                self.changed(cx, &touched);
                let keys = self.keymap.keys(&id).map(format_all).unwrap_or_default();
                Ok(json!({"action": id, "keys": keys, "removed_from": losers}))
            }
            "reset_keybindings" => {
                let reset = self.keymap.reset(p["action"].as_str()).map_err(conflict_error)?;
                if !reset.is_empty() {
                    self.changed(cx, &reset);
                }
                let conflicts: Vec<Value> = self.keymap.conflicts().iter().map(|(_, c)| c.to_json()).collect();
                Ok(json!({"reset": reset, "conflicts": conflicts}))
            }
            "save_settings" => {
                let overrides = self.keymap.overrides();
                let known: Vec<&str> = self.keymap.actions().iter().map(|a| a.id.as_str()).collect();
                let location = self.storage.describe();
                self.storage.save(&overrides, &known).map_err(Error::failed)?;
                log::info!("keybindings: saved {} override(s) to {location}", overrides.len());
                let count = overrides.len();
                self.saved = overrides;
                self.version += 1;
                cx.publish("notice", json!({"level": "info", "text": format!("Keybindings saved to {location}")}));
                Ok(json!({"saved": true, "storage": location, "overrides": count}))
            }
            _ => Err(Error::not_found(method.to_owned())),
        }
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use dither_kernel::Kernel;

    fn kernel_with(storage: Storage, section: Value) -> Kernel {
        let section = serde_json::from_value(section).unwrap();
        let mut k = Kernel::new();
        k.register(KeymapService::with_storage(storage, &section));
        k
    }

    fn scratch(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("dithergl-keymap-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn keys_of(k: &mut Kernel, action: &str) -> Value {
        k.call("keybindings", json!({"action": action})).unwrap()["actions"][0]["keys"].clone()
    }

    #[test]
    fn save_creates_the_settings_folder() {
        let dir = std::env::temp_dir().join(format!("dithergl-newdir-{}", std::process::id()));
        let path = dir.join("nested/dithergl.json");
        save_file(&path, &BTreeMap::from([("quit".to_owned(), vec!["Q".to_owned()])]), &["quit"]).unwrap();
        assert!(std::fs::read_to_string(&path).unwrap().contains("quit"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn lists_every_action_with_defaults() {
        let mut k = kernel_with(Storage::None, json!({}));
        let v = k.call("keybindings", json!({})).unwrap();
        let actions = v["actions"].as_array().unwrap();
        assert_eq!(actions.len(), Keymap::default().actions().len());
        let quit = &actions[0];
        assert_eq!(quit["action"], "quit");
        assert_eq!(quit["keys"], json!(["Q", "ESCAPE"]));
        assert_eq!(quit["default_keys"], json!(["Q", "ESCAPE"]));
        assert_eq!(quit["command"], "quit");
        assert_eq!(quit["modified"], false);
        assert_eq!(v["dirty"], false);
        assert_eq!(v["conflicts"], json!([]));
        assert!(v["fixed"].as_array().unwrap().iter().any(|f| f["keys"] == json!(["MINUS"])));
        let one = k.call("keybindings", json!({"action": "preset_apply:VHS Tape"})).unwrap();
        assert_eq!(one["actions"].as_array().unwrap().len(), 1);
        assert_eq!(one["actions"][0]["params"], json!({"name": "VHS Tape"}));
        assert_eq!(one["actions"][0]["keys"], json!(["CTRL+2"]));
    }

    #[test]
    fn set_validates_and_reports_conflicts_in_error_data() {
        let mut k = kernel_with(Storage::None, json!({}));
        let events = k.listen("keymap.changed");
        let ok = k.call("set_keybinding", json!({"action": "toggle_ui", "keys": ["ctrl+u", "F1"]})).unwrap();
        assert_eq!(ok["keys"], json!(["CTRL+U", "F1"]));
        assert_eq!(events.try_recv().unwrap().data["actions"], json!(["toggle_ui"]));
        assert_eq!(k.call("keybindings", json!({})).unwrap()["dirty"], true);

        let err = k.call("set_keybinding", json!({"action": "toggle_ui", "keys": ["CTRL+NOPE"]})).unwrap_err();
        assert_eq!(err.code, Error::INVALID_PARAMS);
        assert!(err.message.contains("unknown key 'NOPE'"), "{}", err.message);
        assert_eq!(err.data.unwrap()["invalid"][0]["key"], "CTRL+NOPE");

        let err = k.call("set_keybinding", json!({"action": "effect_toggle:glass", "keys": ["F5"]})).unwrap_err();
        assert_eq!(err.code, Error::INVALID_PARAMS);
        assert_eq!(err.message, "F5 is bound to 'Pillow distortion on/off' (force: true moves it to this action)");
        let conflicts = err.data.unwrap()["conflicts"].clone();
        assert_eq!(
            conflicts,
            json!([{"combo": "F5", "action": "effect_toggle:pillow", "label": "Pillow distortion on/off", "fixed": false}])
        );
        assert_eq!(keys_of(&mut k, "effect_toggle:glass"), json!(["F7"]));

        let err = k.call("set_keybinding", json!({"action": "toggle_ui", "keys": ["SHIFT+A"]})).unwrap_err();
        assert!(err.message.contains("fixed key") && err.message.contains("binds it anyway"), "{}", err.message);
        assert_eq!(err.data.unwrap()["conflicts"][0]["fixed"], true);

        let moved =
            k.call("set_keybinding", json!({"action": "effect_toggle:glass", "keys": ["F5"], "force": true})).unwrap();
        assert_eq!(moved["removed_from"], json!(["effect_toggle:pillow"]));
        assert_eq!(keys_of(&mut k, "effect_toggle:pillow"), json!([]));

        // The schema rejects unknown actions and non-list keys before the service runs.
        assert!(k.call("set_keybinding", json!({"action": "nope", "keys": []})).is_err());
        assert!(k.call("set_keybinding", json!({"action": "quit", "keys": "Q"})).is_err());
        let err = k.call("set_keybinding", json!({"action": "quit", "keys": [1]})).unwrap_err();
        assert_eq!(err.data.unwrap()["invalid"][0]["error"], "not a string");
    }

    #[test]
    fn reset_one_or_all() {
        let mut k = kernel_with(Storage::None, json!({"toggle_ui": ["CTRL+U"], "quit": []}));
        assert_eq!(k.call("keybindings", json!({})).unwrap()["dirty"], false, "loaded overrides are not unsaved");
        let r = k.call("reset_keybindings", json!({"action": "quit"})).unwrap();
        assert_eq!(r["reset"], json!(["quit"]));
        assert_eq!(keys_of(&mut k, "quit"), json!(["Q", "ESCAPE"]));
        assert_eq!(keys_of(&mut k, "toggle_ui"), json!(["CTRL+U"]));
        k.call("reset_keybindings", json!({})).unwrap();
        assert_eq!(keys_of(&mut k, "toggle_ui"), json!(["F1"]));
        // Resetting into a key another action took is allowed and reported.
        k.call("set_keybinding", json!({"action": "fullscreen_toggle", "keys": ["F1"], "force": true})).unwrap();
        let r = k.call("reset_keybindings", json!({"action": "toggle_ui"})).unwrap();
        assert_eq!(r["conflicts"][0]["combo"], "F1");
        let v = k.call("keybindings", json!({})).unwrap();
        assert_eq!(v["conflicts"].as_array().unwrap().len(), 1);
        assert_eq!(v["conflicts"][0]["action"], "toggle_ui");
        assert_eq!(v["conflicts"][0]["with"], "fullscreen_toggle");
    }

    #[test]
    fn save_writes_only_the_keybindings_section() {
        let dir = scratch("save");
        let path = dir.join("dithergl.json");
        std::fs::write(
            &path,
            r#"{"scale": 3, "api": {"port": 1}, "keybindings": {"future_action": ["F13"], "quit": ["Q"]}}"#,
        )
        .unwrap();
        let mut k = kernel_with(Storage::File(path.clone()), json!({"quit": ["Q"]}));
        let notices = k.listen("notice");
        k.call("set_keybinding", json!({"action": "toggle_ui", "keys": ["CTRL+U"]})).unwrap();
        k.call("reset_keybindings", json!({"action": "quit"})).unwrap();
        let r = k.call("save_settings", json!({})).unwrap();
        assert_eq!(r["overrides"], 1);
        assert!(notices.try_recv().unwrap().data["text"].as_str().unwrap().contains("dithergl.json"));
        let saved: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(
            saved,
            json!({"scale": 3, "api": {"port": 1}, "keybindings": {"future_action": ["F13"], "toggle_ui": ["CTRL+U"]}})
        );
        assert_eq!(k.call("keybindings", json!({})).unwrap()["dirty"], false);
        assert!(!dir.join(".dithergl.json.tmp").exists());

        // A second start reads it back (through the config loader's section).
        let cfg = Config {
            keybindings: saved["keybindings"].as_object().unwrap().clone(),
            config_path: path.clone(),
            ..Default::default()
        };
        let again = KeymapService::new(&cfg);
        assert_eq!(again.keymap.keys("toggle_ui").map(format_all), Some(vec!["CTRL+U".to_string()]));
        assert!(!again.dirty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn save_creates_the_file_keeps_the_python_shape_and_never_clobbers_bad_json() {
        let dir = scratch("create");
        let path = dir.join("dithergl.json");
        let mut k = kernel_with(Storage::File(path.clone()), json!({}));
        k.call("set_keybinding", json!({"action": "quit", "keys": []})).unwrap();
        k.call("save_settings", json!({})).unwrap();
        let saved: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(saved, json!({"keybindings": {"quit": []}}));

        std::fs::write(&path, r#"{"keybindings": {"bindings": {"quit": ["Q", "ESCAPE"], "x": ["F1"]}}, "ui": {}}"#)
            .unwrap();
        k.call("save_settings", json!({})).unwrap();
        let saved: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(saved, json!({"keybindings": {"bindings": {"quit": [], "x": ["F1"]}}, "ui": {}}));

        std::fs::write(&path, "{not json").unwrap();
        k.call("set_keybinding", json!({"action": "toggle_ui", "keys": ["F13"]})).unwrap();
        let err = k.call("save_settings", json!({})).unwrap_err();
        assert_eq!(err.code, Error::FAILED);
        assert!(err.message.contains("not overwriting"), "{}", err.message);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "{not json");
        assert_eq!(k.call("keybindings", json!({})).unwrap()["dirty"], true, "a failed save stays unsaved");

        let mut none = kernel_with(Storage::None, json!({}));
        assert!(none.call("save_settings", json!({})).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Every action runs a real command with parameters its schema accepts.
    #[test]
    fn every_action_runs_a_valid_command() {
        let store: std::sync::Arc<dyn crate::store::AssetStore> =
            std::sync::Arc::new(crate::store::EmbeddedStore { files: &[] });
        let mut kernel = crate::build_kernel(&Config::default(), store);
        for a in Keymap::default().actions() {
            let spec = kernel.command(a.command).unwrap_or_else(|| panic!("{}: no command {}", a.id, a.command));
            spec.validate(a.params.clone()).unwrap_or_else(|e| panic!("{}: {} {}: {e}", a.id, a.command, a.params));
            // Effect names are checked by the service, not the schema.
            if a.command == "toggle_effect" {
                kernel.call(a.command, a.params.clone()).unwrap_or_else(|e| panic!("{}: {e}", a.id));
            }
        }
        for cmd in ["keybindings", "set_keybinding", "reset_keybindings", "save_settings"] {
            assert!(kernel.command(cmd).is_some(), "{cmd}");
        }
    }
}
