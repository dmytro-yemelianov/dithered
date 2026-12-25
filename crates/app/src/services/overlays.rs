//! `quotes` and `menu` services: drive the quote strip and the overlay menu from
//! `dither_core::text` and hand rendered RGBA images to the display (`overlay.quote`,
//! `overlay.menu`; no attachment means "remove").

use std::sync::Arc;

use dither_core::rng::Rng;
use dither_core::text::{CivilDate, MenuAction, MenuSet, MenuStyle, MenuSystem, OverlayColors, QuoteDeck, QuoteOrder};
use dither_core::RgbaImage;
use dither_kernel::{json, Attachment, CommandSpec, Context, Error, Event, Service, Value};

use super::palette::PaletteService;
use super::state::StateService;

fn colors(cx: &Context<'_>) -> OverlayColors {
    match cx.query::<PaletteService>() {
        Some(p) => OverlayColors::from_selection(&p.selection, &p.adaptive),
        None => OverlayColors::new(&dither_core::palettes::pad16(vec![[0.0; 3], [1.0; 3]])),
    }
}

fn canvas(cx: &Context<'_>) -> Option<(u32, u32)> {
    cx.query::<StateService>().map(|s| (s.view.pixel_width, s.view.pixel_height))
}

fn publish_image(cx: &mut Context<'_>, topic: &str, img: Option<RgbaImage>) {
    match img {
        Some(img) => {
            let data = json!({"width": img.width, "height": img.height});
            cx.publish_with(topic, data, Arc::new(img) as Attachment);
        }
        None => cx.publish(topic, Value::Null),
    }
}

/// Today's date for the menu calendar and WordArt seasons.
pub fn today() -> CivilDate {
    #[cfg(target_arch = "wasm32")]
    {
        let d = js_sys::Date::new_0();
        CivilDate { year: d.get_full_year() as i32, month: d.get_month() + 1, day: d.get_date() }
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
        civil_from_days((secs / 86_400) as i64)
    }
}

/// Days since 1970-01-01 to a proleptic Gregorian date (Howard Hinnant's algorithm).
pub fn civil_from_days(z: i64) -> CivilDate {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let year = (yoe + era * 400 + i64::from(month <= 2)) as i32;
    CivilDate { year, month, day }
}

/// Deep merge: objects merge key by key, anything else replaces.
fn merge_json(dst: &mut Value, src: &Value) {
    match (dst, src) {
        (Value::Object(d), Value::Object(s)) => {
            for (k, v) in s {
                merge_json(d.entry(k.clone()).or_insert(Value::Null), v);
            }
        }
        (d, s) => *d = s.clone(),
    }
}

struct Clock(Option<f64>);

impl Clock {
    fn dt(&mut self, now: f64) -> f64 {
        let dt = self.0.map_or(0.0, |t| (now - t).clamp(0.0, 0.25));
        self.0 = Some(now);
        dt
    }
}

pub struct QuoteService {
    pub deck: QuoteDeck,
    rng: Rng,
    clock: Clock,
    started: bool,
}

impl Default for QuoteService {
    fn default() -> Self {
        Self { deck: QuoteDeck::default(), rng: Rng::from_entropy(), clock: Clock(None), started: false }
    }
}

impl QuoteService {
    fn state(&self) -> Value {
        let d = &self.deck;
        json!({
            "enabled": d.is_enabled(),
            "current": d.current_quote(),
            "index": d.index(),
            "count": d.quotes().len(),
            "set": d.current_set().map(|s| &s.name),
            "set_index": d.set_index(),
            "sets": d.sets().iter().map(|s| json!({"name": s.name, "description": s.description, "language": s.language, "count": s.quotes.len()})).collect::<Vec<_>>(),
            "duration": d.duration(),
            "order": match d.order() { QuoteOrder::Random => "random", _ => "sequential" },
            "scroll_enabled": d.scroll_enabled(),
            "scroll_speed": d.scroll_speed(),
            "scroll_dwell": d.scroll_dwell(),
            "timer": d.timer(),
        })
    }
}

impl Service for QuoteService {
    fn name(&self) -> &'static str {
        "quotes"
    }

    fn commands(&self) -> Vec<CommandSpec> {
        vec![
            CommandSpec::new("quote_state", "The quote strip: current quote, quote sets, timing and scroll settings.")
                .read_only(),
            CommandSpec::new("quote_control", "Show the next or previous quote.")
                .arg("action", json!({"type": "string", "enum": ["next", "prev"]})),
            CommandSpec::new("toggle_quotes", "Show or hide the quote strip (F2)."),
            CommandSpec::new("set_quote_set", "Choose a quote set by name (see quote_state).")
                .arg("name", json!({"type": "string"})),
            CommandSpec::new(
                "quote_settings",
                "Quote timing and scrolling. duration and dwell are in ticks (60 per second).",
            )
            .param("enabled", json!({"type": "boolean"}))
            .param("duration", json!({"type": "integer", "minimum": 1, "maximum": 36000}))
            .param("order", json!({"type": "string", "enum": ["sequential", "random"]}))
            .param("scroll_enabled", json!({"type": "boolean"}))
            .param("scroll_speed", json!({"type": "integer", "minimum": 1, "maximum": 32}))
            .param("scroll_dwell", json!({"type": "integer", "minimum": 0, "maximum": 3600})),
        ]
    }

    fn handle(&mut self, cx: &mut Context<'_>, method: &str, p: Value) -> Result<Value, Error> {
        match method {
            "quote_state" => return Ok(self.state()),
            "quote_control" => match p["action"].as_str() {
                Some("prev") => self.deck.previous(),
                _ => self.deck.next(),
            },
            "toggle_quotes" => {
                let on = !self.deck.is_enabled();
                self.deck.set_enabled(on);
                cx.call("set_show_quote", json!({"visible": on}))?;
            }
            "set_quote_set" => {
                let name = p["name"].as_str().unwrap_or_default();
                if !self.deck.select_set_by_name(name) {
                    let names: Vec<&str> = self.deck.sets().iter().map(|s| s.name.as_str()).collect();
                    return Err(Error::invalid(format!("No quote set '{name}'")).with_data(json!({"available": names})));
                }
            }
            "quote_settings" => {
                if let Some(v) = p["enabled"].as_bool() {
                    self.deck.set_enabled(v);
                    cx.call("set_show_quote", json!({"visible": v}))?;
                }
                if let Some(v) = p["duration"].as_u64() {
                    self.deck.set_duration(v as u32);
                }
                if let Some(v) = p["order"].as_str() {
                    self.deck.set_order(if v == "random" { QuoteOrder::Random } else { QuoteOrder::Sequential });
                }
                if let Some(v) = p["scroll_enabled"].as_bool() {
                    self.deck.set_scroll_enabled(v);
                }
                if let Some(v) = p["scroll_speed"].as_u64() {
                    self.deck.set_scroll_speed(v as u32);
                }
                if let Some(v) = p["scroll_dwell"].as_u64() {
                    self.deck.set_scroll_dwell(v as u32);
                }
            }
            _ => return Err(Error::not_found(method.to_owned())),
        }
        self.deck.mark_dirty();
        Ok(Value::Null)
    }

    fn subscriptions(&self) -> Vec<&'static str> {
        vec!["palette.changed", "state.canvas_resized", "state.changed"]
    }

    fn on_event(&mut self, cx: &mut Context<'_>, event: &Event) {
        match event.topic.as_str() {
            "palette.changed" => self.deck.mark_dirty(),
            "state.canvas_resized" => {
                if let Some((w, _)) = canvas(cx) {
                    self.deck.set_width(w);
                }
                self.deck.mark_dirty();
            }
            // F2 / Display checkbox: the strip and the quote rotation follow `show_quote`.
            "state.changed" if event.data["what"] == "quote" => {
                if let Some(show) = cx.query::<StateService>().map(|s| s.view.show_quote) {
                    if show != self.deck.is_enabled() {
                        self.deck.set_enabled(show);
                        self.deck.mark_dirty();
                    }
                }
            }
            _ => {}
        }
    }

    fn tick(&mut self, cx: &mut Context<'_>) {
        if !self.started {
            self.started = true;
            if let Some((w, _)) = canvas(cx) {
                self.deck.set_width(w);
            }
            self.deck.mark_dirty();
        }
        let dt = self.clock.dt(cx.now());
        if self.deck.update(dt, &mut self.rng) {
            let img = self.deck.render_strip(&colors(cx));
            publish_image(cx, "overlay.quote", img);
        }
    }
}

pub struct MenuService {
    pub menu: MenuSystem,
    rng: Rng,
    clock: Clock,
    started: bool,
    dirty: bool,
}

impl Default for MenuService {
    fn default() -> Self {
        Self { menu: MenuSystem::default(), rng: Rng::from_entropy(), clock: Clock(None), started: false, dirty: false }
    }
}

impl MenuService {
    fn state(&self) -> Value {
        let m = &self.menu;
        json!({
            "visible": m.is_visible(),
            "items": m.display_items(),
            "selected": m.selected(),
            "selected_label": m.selected_label(),
            "depth": m.depth(),
            "can_go_back": m.can_go_back(),
            "in_text": m.in_text(),
            "set_index": m.set_index(),
            "sets": m.sets().iter().map(|s| &s.name).collect::<Vec<_>>(),
            "style": m.style(),
            "wordart": m.wordart_enabled(),
            "calendar": m.calendar_enabled(),
            "autoplay": m.autoplay(),
            "autoplay_with_recording": m.autoplay_with_recording(),
            "canvas": m.canvas_size(),
        })
    }

    fn run_action(&mut self, cx: &mut Context<'_>, action: Option<MenuAction>) -> Value {
        let Some(action) = action else { return Value::Null };
        match &action {
            MenuAction::Quit => cx.publish("window.close", json!({})),
            MenuAction::Selected { label, index } => {
                cx.publish("menu.selected", json!({"label": label, "index": index}))
            }
            MenuAction::OptionChanged { label, value } => {
                cx.publish("menu.option", json!({"label": label, "value": value}))
            }
            _ => {}
        }
        json!(format!("{action:?}"))
    }
}

impl Service for MenuService {
    fn name(&self) -> &'static str {
        "menu"
    }

    fn commands(&self) -> Vec<CommandSpec> {
        vec![
            CommandSpec::new("menu_state", "The overlay menu: visibility, items, selection, menu sets and style.")
                .read_only(),
            CommandSpec::new("menu_toggle", "Show or hide the overlay menu."),
            CommandSpec::new("menu_set_visible", "Show or hide the overlay menu.")
                .arg("visible", json!({"type": "boolean"})),
            CommandSpec::new("menu_navigate", "Move the menu selection (PageUp/PageDown).")
                .arg("direction", json!({"type": "string", "enum": ["up", "down"]})),
            CommandSpec::new(
                "menu_confirm",
                "Activate the selected item (Enter): enter a submenu, cycle an option, go back, quit…",
            ),
            CommandSpec::new("menu_select", "Activate the selected item (the panel's Select button)."),
            CommandSpec::new("menu_back", "Go up one menu level."),
            CommandSpec::new("menu_cycle_option", "Change the selected option item's value.")
                .param("delta", json!({"type": "integer", "default": 1})),
            CommandSpec::new("menu_set", "Choose a menu set by name.").arg("name", json!({"type": "string"})),
            CommandSpec::new("menu_load_json", "Replace the menu sets with JSON (a set object or a list of sets).")
                .arg("json", json!({"type": "string"})),
            CommandSpec::new("menu_settings", "Menu appearance and behaviour.")
                .param("style", json!({"type": "object"}))
                .param("wordart", json!({"type": "boolean"}))
                .param("calendar", json!({"type": "boolean"}))
                .param("calendar_compact", json!({"type": "boolean"}))
                .param("autoplay", json!({"type": "boolean"}))
                .param("autoplay_with_recording", json!({"type": "boolean"}))
                .param("autoplay_speed", json!({"type": "integer", "minimum": 1, "maximum": 3600}))
                .param("refresh_header", json!({"type": "boolean"})),
        ]
    }

    fn handle(&mut self, cx: &mut Context<'_>, method: &str, p: Value) -> Result<Value, Error> {
        let result = match method {
            "menu_state" => return Ok(self.state()),
            "menu_toggle" => {
                self.menu.toggle();
                json!(self.menu.is_visible())
            }
            "menu_set_visible" => {
                self.menu.set_visible(p["visible"].as_bool().unwrap_or(false));
                json!(self.menu.is_visible())
            }
            "menu_navigate" => {
                if p["direction"] == "up" {
                    self.menu.navigate_up();
                } else {
                    self.menu.navigate_down();
                }
                Value::Null
            }
            "menu_confirm" => {
                let a = self.menu.confirm();
                self.run_action(cx, a)
            }
            "menu_select" => {
                let a = self.menu.select();
                self.run_action(cx, a)
            }
            "menu_back" => json!(self.menu.go_back()),
            "menu_cycle_option" => {
                let a = self.menu.cycle_option(p["delta"].as_i64().unwrap_or(1));
                self.run_action(cx, a)
            }
            "menu_set" => {
                let name = p["name"].as_str().unwrap_or_default();
                if !self.menu.select_set_by_name(name) {
                    let names: Vec<&str> = self.menu.sets().iter().map(|s| s.name.as_str()).collect();
                    return Err(Error::invalid(format!("No menu set '{name}'")).with_data(json!({"available": names})));
                }
                Value::Null
            }
            "menu_load_json" => {
                let sets = MenuSet::parse_json(p["json"].as_str().unwrap_or_default())
                    .map_err(|e| Error::invalid(e.to_string()))?;
                if !self.menu.replace_sets(sets) {
                    return Err(Error::invalid("The JSON has no menu sets"));
                }
                Value::Null
            }
            "menu_settings" => {
                if let Some(style) = p.get("style").filter(|v| v.is_object()) {
                    let mut merged = serde_json::to_value(self.menu.style()).unwrap_or_default();
                    merge_json(&mut merged, style);
                    let style: MenuStyle = serde_json::from_value(merged).map_err(|e| Error::invalid(e.to_string()))?;
                    self.menu.set_style(style);
                }
                if let Some(v) = p["wordart"].as_bool() {
                    self.menu.set_wordart_enabled(v, Some(today()), &mut self.rng);
                }
                if let Some(v) = p["calendar"].as_bool() {
                    self.menu.set_calendar_enabled(v);
                }
                if let Some(v) = p["calendar_compact"].as_bool() {
                    self.menu.set_calendar_compact(v);
                }
                if p.get("autoplay").is_some() || p.get("autoplay_with_recording").is_some() {
                    let on = p["autoplay"].as_bool().unwrap_or(self.menu.autoplay());
                    let rec = p["autoplay_with_recording"].as_bool().unwrap_or(self.menu.autoplay_with_recording());
                    self.menu.set_autoplay(on, rec);
                }
                if let Some(v) = p["autoplay_speed"].as_u64() {
                    self.menu.set_autoplay_speed(v as u32);
                }
                if p["refresh_header"].as_bool() == Some(true) {
                    self.menu.refresh_header(true, Some(today()), &mut self.rng);
                }
                Value::Null
            }
            _ => return Err(Error::not_found(method.to_owned())),
        };
        self.dirty = true;
        Ok(result)
    }

    fn subscriptions(&self) -> Vec<&'static str> {
        vec!["palette.changed", "state.canvas_resized"]
    }

    fn on_event(&mut self, cx: &mut Context<'_>, event: &Event) {
        if event.topic == "state.canvas_resized" {
            if let Some((w, h)) = canvas(cx) {
                self.menu.set_canvas_size(w, h);
            }
        }
        self.dirty = true;
    }

    fn tick(&mut self, cx: &mut Context<'_>) {
        if !self.started {
            self.started = true;
            if let Some((w, h)) = canvas(cx) {
                self.menu.set_canvas_size(w, h);
            }
            self.menu.refresh_header(false, Some(today()), &mut self.rng);
        }
        let dt = self.clock.dt(cx.now());
        let tick = self.menu.update(dt, &mut self.rng);
        if let Some(action) = tick.action {
            self.run_action(cx, Some(action));
        }
        if tick.redraw || std::mem::take(&mut self.dirty) {
            let img = self.menu.render(&colors(cx));
            publish_image(cx, "overlay.menu", img);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn style_merge_is_deep() {
        let mut v = json!({"a": 1, "w": {"x": 1, "y": 2}});
        merge_json(&mut v, &json!({"w": {"y": 3}}));
        assert_eq!(v, json!({"a": 1, "w": {"x": 1, "y": 3}}));
    }

    #[test]
    fn civil_dates() {
        let d = civil_from_days(0);
        assert_eq!((d.year, d.month, d.day), (1970, 1, 1));
        let d = civil_from_days(20_759); // 2026-11-02
        assert_eq!((d.year, d.month, d.day), (2026, 11, 2));
        let d = civil_from_days(11_016); // 2000-02-29
        assert_eq!((d.year, d.month, d.day), (2000, 2, 29));
    }
}
