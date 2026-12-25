//! `presets` service: lists presets and applies them by messaging the services that own
//! the state (canvas, dithering, palette, effects), exactly as a script would.

use dither_core::presets;
use dither_kernel::{json, CommandSpec, Context, Error, Service, Value};

use super::palette::PaletteService;
use super::state::StateService;

#[derive(Default)]
pub struct PresetService {
    /// Name of the last applied preset ("" before any).
    pub current: String,
}

impl Service for PresetService {
    fn name(&self) -> &'static str {
        "presets"
    }

    fn commands(&self) -> Vec<CommandSpec> {
        let names: Vec<&str> = presets::names();
        vec![
            CommandSpec::new("list_presets", "Display presets that apply_preset accepts.").read_only(),
            CommandSpec::new(
                "apply_preset",
                "Apply a display preset: resets every parameter, then applies the preset's values (resolution, scale, palette, dithering, effects).",
            )
            .arg("name", json!({"type": "string", "enum": names})),
        ]
    }

    fn handle(&mut self, cx: &mut Context<'_>, method: &str, p: Value) -> Result<Value, Error> {
        match method {
            "list_presets" => Ok(json!(presets::all()
                .iter()
                .map(|p| json!({"name": p.name, "description": p.description, "hotkey": p.hotkey}))
                .collect::<Vec<_>>())),
            "apply_preset" => {
                let name = p["name"].as_str().unwrap_or_default();
                let plan = presets::plan(name).ok_or_else(|| Error::invalid(format!("Unknown preset '{name}'")))?;
                let (view, mut effects) = match cx.query::<StateService>() {
                    Some(s) => (s.view.clone(), s.effects.clone()),
                    None => return Err(Error::failed("state service missing")),
                };
                let selection = cx.query::<PaletteService>().map(|p| p.selection.clone()).unwrap_or_default();
                // Resize only when the size changes (Python did the same; it keeps history buffers).
                if (view.pixel_width, view.pixel_height) != (plan.pixel_width, plan.pixel_height) {
                    cx.call("set_pixel_size", json!({"width": plan.pixel_width, "height": plan.pixel_height}))?;
                }
                if view.scale != plan.scale {
                    cx.call("set_scale", json!({"scale": plan.scale}))?;
                }
                cx.call("set_dither_mode", json!({"mode": plan.dither_mode}))?;
                // Presets predate the error-diffusion options: a preset resets them.
                let d = super::state::View::default();
                cx.call("set_diffusion", json!({"serpentine": d.serpentine, "strength": d.diffusion_strength}))?;
                if let Some(id) = plan.pattern_id {
                    cx.call("set_pattern", json!({"id": id}))?;
                }
                plan.apply_effects(&mut effects);
                let values = match serde_json::to_value(&effects) {
                    Ok(Value::Object(m)) => m,
                    _ => return Err(Error::failed("could not encode effects")),
                };
                cx.call("set_effect_params", json!({"values": values}))?;
                cx.call("set_palette_selection", json!({"selection": plan.palette_over(&selection)}))?;
                self.current = plan.name.clone();
                cx.publish("preset.applied", json!({"name": plan.name}));
                cx.publish("notice", json!({"level": "info", "text": format!("Preset: {}", plan.name)}));
                Ok(Value::Null)
            }
            _ => Err(Error::not_found(method.to_owned())),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use dither_kernel::json;

    use crate::services::state::StateService;

    #[test]
    fn a_preset_resets_the_diffusion_options() {
        let store: Arc<dyn crate::store::AssetStore> = Arc::new(crate::store::EmbeddedStore { files: &[] });
        let mut k = crate::build_kernel(&crate::config::Config::default(), store);
        k.call("set_dither_mode", json!({"mode": 11})).unwrap();
        k.call("set_diffusion", json!({"serpentine": false, "strength": 0.3})).unwrap();
        k.call("apply_preset", json!({"name": "Retro Mac"})).unwrap();
        let v = k.service::<StateService>().unwrap().view.clone();
        assert_eq!((v.dither_mode, v.serpentine, v.diffusion_strength), (6, true, 1.0));
    }
}
