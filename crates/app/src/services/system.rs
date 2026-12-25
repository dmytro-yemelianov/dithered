//! `system` service: the aggregate `get_state`, plus commands the display host carries out
//! itself (`screenshot`, `quit`). They are declared here so they are listed and validated
//! like every other command.

use dither_core::palettes::PALETTE_MODES;
use dither_core::DITHER_MODES;
use dither_kernel::{json, CommandSpec, Context, Error, Service, Value};

use super::assets::AssetService;
use super::palette::PaletteService;
use super::presets::PresetService;
use super::recorder::RecorderService;
use super::state::StateService;
use super::video::VideoService;

/// Commands the host runs on the frame loop because they need the GPU or the window.
pub const HOST_COMMANDS: &[&str] = &["screenshot", "quit", "services"];

/// Extra state providers (recording status etc.), filled in by the host.
pub type Extra = Box<dyn Fn(&Context<'_>) -> Vec<(&'static str, Value)>>;

#[derive(Default)]
pub struct SystemService {
    /// Window size in points, as last reported by the host.
    pub window_size: [u32; 2],
    extra: Vec<Extra>,
}

impl SystemService {
    pub fn with_extra(mut self, extra: Extra) -> Self {
        self.extra.push(extra);
        self
    }
}

/// `get_state` (port of `api/app_commands.get_state`).
pub fn get_state(cx: &Context<'_>, window_size: [u32; 2], extra: &[Extra]) -> Value {
    let mut out = json!({});
    if let Some(st) = cx.query::<StateService>() {
        let v = &st.view;
        let mode = v.dither_mode.clamp(0, DITHER_MODES.len() as i32 - 1) as usize;
        let effects: Vec<String> =
            dither_core::EffectsState::effect_names().into_iter().filter(|n| st.effects.is_enabled(n)).collect();
        out["dither_mode"] = json!({"index": v.dither_mode, "name": DITHER_MODES[mode]});
        out["dither_modes"] = json!(DITHER_MODES);
        out["diffusion"] = json!({"serpentine": v.serpentine, "strength": v.diffusion_strength});
        out["pixel_size"] = json!([v.pixel_width, v.pixel_height]);
        out["scale"] = json!(v.scale);
        out["zoom"] = json!(v.target_zoom);
        out["pan"] = json!(v.target_pan);
        out["ui_visible"] = json!(v.ui_visible);
        out["show_quote"] = json!(v.show_quote);
        out["effects_enabled"] = json!(effects);
    }
    if let Some(pal) = cx.query::<PaletteService>() {
        let mode = pal.selection.mode.min(PALETTE_MODES.len() - 1);
        out["palette_mode"] = json!({"index": mode, "name": PALETTE_MODES[mode]});
        out["palette_modes"] = json!(PALETTE_MODES);
        out["palette"] = json!(pal.selection.label());
    }
    if let Some(assets) = cx.query::<AssetService>() {
        out["image"] = json!(assets.current.as_ref().map(|c| &c.name));
        out["source"] = json!(assets.current);
        out["loading"] = json!(assets.loading);
    }
    if let Some(r) = cx.query::<RecorderService>() {
        out["recording"] = r.info();
    }
    if let Some(v) = cx.query::<VideoService>().filter(|v| v.is_active()) {
        out["video"] = v.status();
    }
    if let Some(p) = cx.query::<PresetService>() {
        out["preset"] = json!(p.current);
    }
    out["window_size"] = json!(window_size);
    for provider in extra {
        for (k, v) in provider(cx) {
            out[k] = v;
        }
    }
    out
}

impl Service for SystemService {
    fn name(&self) -> &'static str {
        "system"
    }

    fn commands(&self) -> Vec<CommandSpec> {
        vec![
            CommandSpec::new(
                "get_state",
                "Current image, dither and palette mode, canvas size, scale, enabled effects, UI visibility and recording status.",
            )
            .read_only(),
            CommandSpec::new(
                "screenshot",
                "PNG of the current frame as base64. region 'window' is the whole window without the UI; 'canvas' is only the visible image area; 'pixels' is the dithered canvas at its own resolution, before screen effects.",
            )
            .param("region", json!({"type": "string", "enum": ["window", "canvas", "pixels"], "default": "window"}))
            .param("max_width", json!({"type": "integer", "minimum": 16, "maximum": 8192, "default": 1024}))
            .read_only(),
            CommandSpec::new("quit", "Close the application."),
            CommandSpec::new("services", "Kernel services and how often the supervisor restarted each.").read_only(),
        ]
    }

    fn handle(&mut self, cx: &mut Context<'_>, method: &str, _p: Value) -> Result<Value, Error> {
        match method {
            "get_state" => Ok(get_state(cx, self.window_size, &self.extra)),
            "screenshot" | "quit" => Err(Error::failed(format!("{method} runs on the display host"))),
            "services" => Err(Error::failed("services is answered by the host")),
            _ => Err(Error::not_found(method.to_owned())),
        }
    }
}
