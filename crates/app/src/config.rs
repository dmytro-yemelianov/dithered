//! Settings: defaults, the optional `dithergl.json` file, environment variables and
//! command-line flags (in increasing priority).

use serde::Deserialize;

use crate::services::state::View;

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct Config {
    pub pixel_width: u32,
    pub pixel_height: u32,
    pub scale: u32,
    pub default_image: String,
    /// Asset folder (native). Empty: `./assets`, then `../assets`.
    pub assets_dir: String,
    #[cfg(not(target_arch = "wasm32"))]
    pub api: crate::api::ApiConfig,
    /// Saved keybinding overrides (`action -> [combo, ...]`), from the file's `keybindings`
    /// section; the `keymap` service applies them.
    pub keybindings: serde_json::Map<String, serde_json::Value>,
    /// The settings file (absolute): `dithergl.json` in the working directory; a packaged macOS
    /// app without one uses the user's Application Support folder. `save_settings` writes the
    /// keybindings there.
    #[cfg(not(target_arch = "wasm32"))]
    pub config_path: std::path::PathBuf,
    /// Where recordings go unless `recording_settings` changes it.
    pub recordings_dir: String,
    /// Why the control API must not start: the settings that hold its token are unreadable.
    #[cfg(not(target_arch = "wasm32"))]
    #[serde(skip)]
    pub api_refused: Option<String>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            pixel_width: 192,
            pixel_height: 256,
            scale: 4,
            default_image: "lisa.jpg".into(),
            assets_dir: String::new(),
            #[cfg(not(target_arch = "wasm32"))]
            api: Default::default(),
            keybindings: Default::default(),
            #[cfg(not(target_arch = "wasm32"))]
            config_path: "dithergl.json".into(),
            recordings_dir: "demo_recordings".into(),
            #[cfg(not(target_arch = "wasm32"))]
            api_refused: None,
        }
    }
}

impl Config {
    pub fn initial_view(&self) -> View {
        View { pixel_width: self.pixel_width, pixel_height: self.pixel_height, scale: self.scale, ..View::default() }
    }

    /// Native: file, then env, then `args` (`--assets DIR`, `--api`, `--port N`, `--token T`).
    #[cfg(not(target_arch = "wasm32"))]
    pub fn load(args: &[String]) -> Self {
        let mut cfg = Self::default();
        // Finder starts a packaged app with `/` as its working directory.
        let home = std::env::var_os("HOME").map(std::path::PathBuf::from);
        let bundle = std::env::current_exe().ok().zip(home).and_then(|(exe, home)| bundle_paths(&exe, &home));
        if let Some((config, recordings)) = bundle {
            if !cfg.config_path.is_file() {
                cfg.config_path = config;
            }
            cfg.recordings_dir = recordings.to_string_lossy().into_owned();
        }
        let path = cfg.config_path.clone();
        match std::fs::read_to_string(&path) {
            Ok(text) => cfg.merge_text(&text, &path),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => cfg.refuse_api(format!("{}: {e}", path.display())),
        }
        if let Ok(abs) = std::path::absolute(&cfg.config_path) {
            cfg.config_path = abs;
        }
        cfg.merge_env(|k| std::env::var(k).ok());
        cfg.merge_args(args);
        cfg
    }

    /// Merges the text of the settings file at `path`.
    #[cfg(not(target_arch = "wasm32"))]
    fn merge_text(&mut self, text: &str, path: &std::path::Path) {
        let shown = path.display();
        match serde_json::from_str::<serde_json::Value>(text.trim_start_matches('\u{feff}')) {
            Ok(v) => {
                self.merge_json(&v);
                log::info!("config: {shown}");
            }
            Err(e) => self.refuse_api(format!("{shown}: {e}")),
        }
    }

    /// Settings that may hold the API token can't be read: running the API without the token
    /// would open it to every local process, so it stays off until a token is given elsewhere.
    #[cfg(not(target_arch = "wasm32"))]
    fn refuse_api(&mut self, reason: String) {
        log::warn!("config: {reason}");
        self.api_refused = Some(reason);
    }

    /// The `api` section, field by field, so that one bad value does not discard the others.
    #[cfg(not(target_arch = "wasm32"))]
    fn merge_api(&mut self, api: &serde_json::Value) {
        use serde_json::Value;
        let Some(api) = api.as_object() else {
            return self.refuse_api("\"api\" is not an object".into());
        };
        let bad = |key: &str, v: &Value| log::warn!("config: ignoring \"api\".\"{key}\": {v}");
        for (key, v) in api {
            match (key.as_str(), v) {
                ("enabled", Value::Bool(on)) => self.api.enabled = *on,
                ("host", Value::String(host)) => self.api.host = host.clone(),
                ("port", v) => match v.as_u64().and_then(|p| u16::try_from(p).ok()) {
                    Some(port) => self.api.port = port,
                    None => bad(key, v),
                },
                ("token", Value::String(token)) => self.api.token = token.clone(),
                // Not logged: it may be the secret itself.
                ("token", _) => self.refuse_api("\"api\".\"token\" is not a string".into()),
                ("enabled" | "host", v) => bad(key, v),
                _ => {}
            }
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn set_token(&mut self, token: String) {
        if !token.is_empty() {
            self.api_refused = None;
        }
        self.api.token = token;
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn merge_json(&mut self, v: &serde_json::Value) {
        // Accepts the flat shape and the Python config's nested "rendering" section.
        let r = v.get("rendering").unwrap_or(v);
        let u = |k: &str| r.get(k).and_then(|x| x.as_u64()).map(|x| x as u32);
        if let Some(x) = u("pixel_width") {
            self.pixel_width = x;
        }
        if let Some(x) = u("pixel_height") {
            self.pixel_height = x;
        }
        if let Some(x) = u("scale_factor").or_else(|| u("scale")) {
            self.scale = x;
        }
        if let Some(d) = v.get("assets_dir").and_then(|x| x.as_str()) {
            self.assets_dir = d.to_owned();
        }
        if let Some(api) = v.get("api").filter(|a| !a.is_null()) {
            self.merge_api(api);
        }
        // `{"keybindings": {action: [combo, ...]}}`, or the Python shape with a nested `bindings`.
        if let Some(kb) = v.get("keybindings").and_then(|x| x.as_object()) {
            self.keybindings = kb.get("bindings").and_then(|b| b.as_object()).unwrap_or(kb).clone();
        }
    }

    /// `DITHERGL_*` variables; the Python names `MODERN_DITHER_API_*` are accepted too.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn merge_env(&mut self, get: impl Fn(&str) -> Option<String>) {
        let var = |name: &str| get(&format!("DITHERGL_{name}")).or_else(|| get(&format!("MODERN_DITHER_{name}")));
        if let Some(v) = var("API_ENABLED") {
            self.api.enabled = matches!(v.to_ascii_lowercase().as_str(), "1" | "true" | "yes" | "on");
        }
        if let Some(v) = var("API_HOST") {
            self.api.host = v;
        }
        if let Some(v) = var("API_PORT").and_then(|v| v.parse().ok()) {
            self.api.port = v;
        }
        if let Some(v) = var("API_TOKEN") {
            self.set_token(v);
        }
        if let Some(v) = var("ASSETS") {
            self.assets_dir = v;
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn merge_args(&mut self, args: &[String]) {
        let mut it = args.iter();
        while let Some(a) = it.next() {
            match a.as_str() {
                "--assets" => self.assets_dir = it.next().cloned().unwrap_or_default(),
                "--api" => self.api.enabled = true,
                "--port" => {
                    if let Some(p) = it.next().and_then(|p| p.parse().ok()) {
                        self.api.port = p;
                    }
                }
                "--token" => self.set_token(it.next().cloned().unwrap_or_default()),
                "--image" => self.default_image = it.next().cloned().unwrap_or_default(),
                _ => {}
            }
        }
    }

    /// The asset folder to use (native).
    #[cfg(not(target_arch = "wasm32"))]
    pub fn assets_root(&self) -> std::path::PathBuf {
        if !self.assets_dir.is_empty() {
            return self.assets_dir.clone().into();
        }
        for c in ["assets", "../assets", "../../assets"] {
            if std::path::Path::new(c).is_dir() {
                return c.into();
            }
        }
        // Next to the executable (release archives), or in the bundle's Resources (macOS .app).
        if let Some(exe_dir) = std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.to_path_buf())) {
            for dir in [exe_dir.join("assets"), exe_dir.join("../Resources/assets")] {
                if dir.is_dir() {
                    return dir;
                }
            }
        }
        "assets".into()
    }
}

/// Per-user places for a packaged macOS app: the settings file and the recordings folder.
#[cfg(not(target_arch = "wasm32"))]
fn bundle_paths(exe: &std::path::Path, home: &std::path::Path) -> Option<(std::path::PathBuf, std::path::PathBuf)> {
    let contents = exe.parent().filter(|d| d.ends_with("Contents/MacOS"))?.parent()?;
    contents.parent()?.extension().filter(|e| *e == "app")?;
    Some((home.join("Library/Application Support/ditherGL/dithergl.json"), home.join("Movies/ditherGL")))
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;

    #[test]
    fn one_bad_api_field_does_not_discard_the_token() {
        let mut c = Config::default();
        c.merge_json(&serde_json::json!({"api": {"enabled": true, "port": "47265", "token": "secret"}}));
        assert_eq!((c.api.enabled, c.api.port, c.api.token.as_str()), (true, 47265, "secret"));
        assert_eq!(c.api_refused, None);
    }

    #[test]
    fn an_unreadable_token_refuses_the_api_until_one_is_given() {
        for api in [serde_json::json!({"token": 1234}), serde_json::json!("on")] {
            let mut c = Config::default();
            c.merge_json(&serde_json::json!({ "api": api }));
            c.merge_args(&["--api".into()]);
            assert!(c.api_refused.is_some(), "{api}");
            c.merge_args(&["--token".into(), "t".into()]);
            assert_eq!((c.api_refused.as_deref(), c.api.token.as_str()), (None, "t"));
        }
        let mut c = Config::default();
        c.merge_text("{\"api\": {\"token\": \"secret\"},}", std::path::Path::new("x.json"));
        assert!(c.api_refused.is_some(), "a file with a syntax error may have held a token");
        c.merge_env(|k| (k == "DITHERGL_API_TOKEN").then(|| "t".into()));
        assert_eq!(c.api_refused, None);
    }

    #[test]
    fn a_mac_bundle_keeps_its_files_in_the_home_folder() {
        let home = std::path::Path::new("/Users/me");
        let exe = std::path::Path::new("/Applications/ditherGL.app/Contents/MacOS/dithergl");
        let (config, recordings) = bundle_paths(exe, home).expect("a bundle");
        assert_eq!(config, home.join("Library/Application Support/ditherGL/dithergl.json"));
        assert_eq!(recordings, home.join("Movies/ditherGL"));
        assert!(bundle_paths(std::path::Path::new("/src/target/release/dithergl"), home).is_none());
    }

    #[test]
    fn env_and_args_override_file() {
        let mut c = Config::default();
        c.merge_json(&serde_json::json!({"rendering": {"pixel_width": 320, "scale_factor": 2}, "api": {"enabled": false, "port": 1}}));
        assert_eq!((c.pixel_width, c.scale, c.api.port), (320, 2, 1));
        c.merge_env(|k| match k {
            "MODERN_DITHER_API_ENABLED" => Some("1".into()),
            "DITHERGL_API_PORT" => Some("5000".into()),
            _ => None,
        });
        assert!(c.api.enabled);
        assert_eq!(c.api.port, 5000);
        c.merge_args(&["--port".into(), "6000".into(), "--assets".into(), "/x".into()]);
        assert_eq!((c.api.port, c.assets_dir.as_str()), (6000, "/x"));
    }

    #[test]
    fn reads_the_keybindings_section_flat_or_python_nested() {
        let mut c = Config::default();
        assert!(c.keybindings.is_empty());
        c.merge_json(&serde_json::json!({"keybindings": {"toggle_ui": ["CTRL+U"]}}));
        assert_eq!(c.keybindings["toggle_ui"], serde_json::json!(["CTRL+U"]));
        c.merge_json(&serde_json::json!({"keybindings": {"bindings": {"quit": []}}}));
        assert_eq!(serde_json::Value::Object(c.keybindings.clone()), serde_json::json!({"quit": []}));
        c.merge_json(&serde_json::json!({"keybindings": 3}));
        assert_eq!(c.keybindings.len(), 1, "a malformed section is ignored");
    }
}
