//! The floating panel windows and the registry of which panels exist.

mod about;
mod assets;
mod display;
mod effects;
mod info;
mod overlay_menu;
mod palette;
mod panel_controls;
mod pipeline;
mod presets;
mod quotes;
mod recording;
mod settings;
mod shader;
mod video;

use eframe::egui;

use super::data::{Actions, Snapshot, Specs};
use super::{Sheet, UiState};
pub use recording::output_dir as recording_output_dir;

/// A toggleable panel window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Panel {
    Presets,
    Palette,
    Display,
    Assets,
    Effects,
    Quotes,
    Pipeline,
    Recording,
    Settings,
    Menu,
    VideoControls,
    Info,
    PanelControls,
}

impl Panel {
    pub const COUNT: usize = 13;

    /// The View menu entries, in the Python order. "Panel Controls" is excluded from these and
    /// from Show All / Hide All, as in Python, but it has its own View entry so it can be
    /// reopened (Python lost it for the session once closed).
    pub const VIEW: [Panel; 12] = [
        Panel::Presets,
        Panel::Palette,
        Panel::Display,
        Panel::Assets,
        Panel::Effects,
        Panel::Quotes,
        Panel::Pipeline,
        Panel::Recording,
        Panel::Settings,
        Panel::Menu,
        Panel::VideoControls,
        Panel::Info,
    ];

    /// Label in the View menu.
    pub fn label(self) -> &'static str {
        match self {
            Panel::Presets => "Presets",
            Panel::Palette => "Palette",
            Panel::Display => "Display",
            Panel::Assets => "Assets",
            Panel::Effects => "Effects",
            Panel::Quotes => "Quotes",
            Panel::Pipeline => "Pipeline",
            Panel::Recording => "Recording",
            Panel::Settings => "Settings",
            Panel::Menu => "Menu",
            Panel::VideoControls => "Video Controls",
            Panel::Info => "Info",
            Panel::PanelControls => "Panel Controls",
        }
    }

    /// Window title.
    pub fn title(self) -> &'static str {
        match self {
            Panel::Pipeline => "Pipeline Order",
            Panel::Menu => "Overlay Menu Settings",
            other => other.label(),
        }
    }

    /// Default position and size: the Python FIRST_USE_EVER layout, moved right by 165 px so
    /// the first column clears the Panel Controls strip instead of sitting under it (egui keeps
    /// windows on screen, so columns past the window edge slide in). For Panel Controls the
    /// size is its width and maximum height (it fits its content).
    fn default_rect(self, screen: egui::Rect) -> ([f32; 2], [f32; 2]) {
        match self {
            Panel::Presets => ([175.0, 30.0], [330.0, 260.0]),
            Panel::Palette => ([175.0, 220.0], [330.0, 300.0]),
            Panel::Display => ([515.0, 30.0], [330.0, 300.0]),
            Panel::Assets => ([535.0, 30.0], [300.0, 300.0]),
            Panel::Effects => ([535.0, 240.0], [300.0, 300.0]),
            Panel::Quotes => ([845.0, 200.0], [300.0, 260.0]),
            Panel::Pipeline => ([1175.0, 30.0], [340.0, 250.0]),
            Panel::Recording => ([175.0, 540.0], [350.0, 250.0]),
            Panel::Settings => ([1175.0, 480.0], [420.0, 480.0]),
            Panel::Menu => ([1175.0, 480.0], [320.0, 300.0]),
            Panel::Info => ([845.0, 30.0], [300.0, 150.0]),
            Panel::VideoControls => {
                let (w, h) = (500.0, 150.0);
                ([((screen.width() - w) / 2.0).max(0.0), (screen.height() - h - 40.0).max(0.0)], [w, h])
            }
            Panel::PanelControls => ([10.0, 25.0], [120.0, (screen.height() * 0.9 - 25.0).max(100.0)]),
        }
    }
}

/// What a panel body gets: UI state, the command catalogue, the snapshot and the outbox.
pub struct Cx<'a> {
    pub st: &'a mut UiState,
    pub specs: &'a Specs,
    pub snap: &'a Snapshot,
    pub acts: &'a mut Actions,
}

impl Cx<'_> {
    pub fn send(&mut self, method: &str, params: dither_kernel::Value) {
        self.acts.send(method, params);
    }
}

/// Window frame with a translucent fill.
pub fn panel_frame(ctx: &egui::Context, fill: egui::Color32) -> egui::Frame {
    egui::Frame::window(&ctx.style()).fill(fill)
}

/// A standard closable panel window (scrolls when its content is taller than the window).
fn window(ctx: &egui::Context, cx: &mut Cx, panel: Panel, body: impl FnOnce(&mut egui::Ui, &mut Cx)) {
    if !cx.st.is_open(panel) {
        return;
    }
    let (pos, size) = panel.default_rect(ctx.content_rect());
    let mut open = true;
    egui::Window::new(panel.title())
        .open(&mut open)
        .default_pos(pos)
        .default_size(size)
        .vscroll(true)
        .frame(panel_frame(ctx, super::PANEL_FILL))
        .show(ctx, |ui| body(ui, cx));
    if !open {
        cx.st.set_open(panel, false);
    }
}

/// The tabs of the touch layout, most used first.
const TABS: [Panel; 12] = [
    Panel::Presets,
    Panel::Assets,
    Panel::Palette,
    Panel::Effects,
    Panel::Display,
    Panel::Recording,
    Panel::VideoControls,
    Panel::Pipeline,
    Panel::Quotes,
    Panel::Menu,
    Panel::Settings,
    Panel::Info,
];

/// Width of the tab column when the screen is wider than high.
const TAB_COLUMN: f32 = 124.0;

/// The layout for phones and tablets: a row of tabs at the bottom and at most one panel, docked above them,
/// so the picture stays visible. On a screen lying on its side, where height is scarce, the tabs
/// are a column on the left and the panel is on the right.
pub fn draw_touch(ctx: &egui::Context, st: &mut UiState, specs: &Specs, snap: &Snapshot, acts: &mut Actions) {
    let shader = super::data::str_of(&snap.shader, &["name"]);
    let mut sheet = st.dock().filter(|s| *s != Sheet::Shader || shader.is_some());
    let screen = ctx.content_rect();
    let wide = screen.width() > screen.height();
    let shader_tab = shader.is_some().then_some((Sheet::Shader, "Shader"));
    let tabs: Vec<_> = shader_tab
        .into_iter()
        .chain(TABS.map(|p| (Sheet::Panel(p), if p == Panel::VideoControls { "Video" } else { p.label() })))
        .collect();
    let mut tab = |ui: &mut egui::Ui, (tab, label): (Sheet, &str), size: egui::Vec2| {
        let open = sheet == Some(tab);
        let button = egui::Button::selectable(open, label).frame_when_inactive(true).min_size(size);
        if ui.add(button).clicked() {
            sheet = (!open).then_some(tab);
        }
    };
    if wide {
        egui::SidePanel::left("tabs_side").exact_width(TAB_COLUMN).resizable(false).show(ctx, |ui| {
            egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                let width = ui.available_width();
                tabs.iter().for_each(|t| tab(ui, *t, egui::vec2(width, 0.0)));
            });
        });
    } else {
        egui::TopBottomPanel::bottom("tabs").show(ctx, |ui| {
            ui.add_space(4.0);
            egui::ScrollArea::horizontal().show(ui, |ui| {
                ui.horizontal(|ui| tabs.iter().for_each(|t| tab(ui, *t, egui::Vec2::ZERO)));
            });
            ui.add_space(4.0);
        });
    }
    st.set_sheet(sheet);
    let cx = &mut Cx { st, specs, snap, acts };
    if let Some(sheet) = sheet {
        let body = |ui: &mut egui::Ui| {
            ui.add_space(4.0);
            egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| match sheet {
                Sheet::Panel(p) => panel_body(p, ui, cx),
                Sheet::Shader => shader::body(ui, cx, shader.as_deref().unwrap_or_default()),
            });
        };
        if wide {
            egui::SidePanel::right("sheet")
                .exact_width((screen.width() * 0.42).min(360.0))
                .resizable(false)
                .show(ctx, body);
        } else {
            egui::TopBottomPanel::bottom("sheet").exact_height(screen.height() * 0.42).show(ctx, body);
        }
    }
    about::window(ctx, cx);
}

/// What a panel shows, without its window.
fn panel_body(panel: Panel, ui: &mut egui::Ui, cx: &mut Cx) {
    match panel {
        Panel::Presets => presets::ui(ui, cx),
        Panel::Palette => palette::ui(ui, cx),
        Panel::Display => display::ui(ui, cx),
        Panel::Assets => assets::ui(ui, cx),
        Panel::Effects => effects::ui(ui, cx),
        Panel::Quotes => quotes::ui(ui, cx),
        Panel::Pipeline => pipeline::ui(ui, cx),
        Panel::Recording => recording::ui(ui, cx),
        Panel::Settings => settings::ui(ui, cx),
        Panel::Menu => overlay_menu::ui(ui, cx),
        Panel::VideoControls => video::ui(ui, cx),
        Panel::Info => info::ui(ui, cx),
        Panel::PanelControls => panel_controls::body(ui, cx),
    }
}

/// Draws every open panel, in the Python draw order.
pub fn draw_all(ctx: &egui::Context, st: &mut UiState, specs: &Specs, snap: &Snapshot, acts: &mut Actions) {
    let cx = &mut Cx { st, specs, snap, acts };
    window(ctx, cx, Panel::Presets, presets::ui);
    window(ctx, cx, Panel::Palette, palette::ui);
    window(ctx, cx, Panel::Display, display::ui);
    window(ctx, cx, Panel::Assets, assets::ui);
    window(ctx, cx, Panel::Effects, effects::ui);
    shader::window(ctx, cx);
    window(ctx, cx, Panel::Recording, recording::ui);
    window(ctx, cx, Panel::Info, info::ui);
    window(ctx, cx, Panel::Quotes, quotes::ui);
    window(ctx, cx, Panel::Pipeline, pipeline::ui);
    window(ctx, cx, Panel::Settings, settings::ui);
    window(ctx, cx, Panel::Menu, overlay_menu::ui);
    panel_controls::window(ctx, cx);
    video::window(ctx, cx);
    about::window(ctx, cx);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::data::Wants;
    use dither_kernel::{json, CommandSpec};

    /// Runs one headless egui frame with every panel open and returns the queued commands.
    pub(crate) fn run_frame(snap: &Snapshot, specs: &Specs, st: &mut UiState) -> Actions {
        let ctx = egui::Context::default();
        super::super::style(&ctx, false);
        let mut acts = Actions::default();
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1280.0, 1024.0))),
            ..Default::default()
        };
        let _ = ctx.run(input, |ctx| {
            super::super::menu_bar::draw(ctx, st, specs, snap, &mut acts);
            draw_all(ctx, st, specs, snap, &mut acts);
        });
        acts
    }

    fn all_open() -> UiState {
        let mut st = UiState::default();
        for p in Panel::VIEW {
            st.set_open(p, true);
        }
        st.show_about = true;
        st
    }

    /// One pass of the touch layout; returns the room left for the picture.
    fn phone_frame(ctx: &egui::Context, st: &mut UiState, w: f32, h: f32, events: Vec<egui::Event>) -> egui::Rect {
        let (snap, specs) = (Snapshot::default(), Specs::default());
        let mut acts = Actions::default();
        let screen_rect = Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(w, h)));
        let mut free = egui::Rect::NOTHING;
        let _ = ctx.run(egui::RawInput { screen_rect, events, ..Default::default() }, |ctx| {
            super::super::menu_bar::draw(ctx, st, &specs, &snap, &mut acts);
            draw_touch(ctx, st, &specs, &snap, &mut acts);
            free = ctx.available_rect();
        });
        free
    }

    #[test]
    fn every_panel_leaves_room_for_the_picture_on_phones_and_tablets() {
        for (w, h) in [(402.0, 700.0), (874.0, 340.0), (744.0, 1050.0), (1133.0, 650.0)] {
            for panel in Panel::VIEW {
                let ctx = egui::Context::default();
                super::super::style(&ctx, true);
                let mut st = UiState { touch: true, ..Default::default() };
                st.set_open(panel, true);
                phone_frame(&ctx, &mut st, w, h, vec![]);
                let free = phone_frame(&ctx, &mut st, w, h, vec![]);
                assert!(free.width() >= 340.0 && free.height() >= 270.0, "{panel:?} on {w}x{h}: {free:?}");
            }
        }
    }

    #[test]
    fn panel_tables_are_consistent() {
        assert_eq!(Panel::PanelControls as usize + 1, Panel::COUNT);
        assert!(!Panel::VIEW.contains(&Panel::PanelControls));
        assert_eq!(Panel::Menu.title(), "Overlay Menu Settings");
        assert_eq!(Panel::Pipeline.title(), "Pipeline Order");
        assert_eq!(Panel::VideoControls.label(), "Video Controls");
    }

    #[test]
    fn every_panel_draws_without_optional_services() {
        // Only the always-present services: optional panels show "not available yet".
        let snap = Snapshot::default();
        let mut st = all_open();
        let acts = run_frame(&snap, &Specs::default(), &mut st);
        assert!(acts.calls.is_empty(), "drawing alone must not send commands: {:?}", acts.calls);
    }

    #[test]
    fn every_panel_draws_with_optional_services() {
        let mut specs = Specs::default();
        for name in [
            "list_presets",
            "apply_preset",
            "quote_state",
            "menu_state",
            "recording_status",
            "video_status",
            "audio_status",
        ] {
            specs.insert(CommandSpec::new(name, ""));
        }
        specs.insert(
            CommandSpec::new("recording", "")
                .arg("action", json!({"type": "string", "enum": ["start", "stop", "pause", "resume", "toggle"]})),
        );
        specs.insert(
            CommandSpec::new("video_control", "")
                .arg("action", json!({"type": "string"}))
                .param("value", json!({"type": "number"})),
        );
        specs.insert(CommandSpec::new("quote_settings", "").param("values", json!({"type": "object"})));
        specs.insert(CommandSpec::new("menu_settings", "").param("values", json!({"type": "object"})));
        let snap = Snapshot {
            state: json!({"preset": "VHS Tape", "image": "lisa.jpg", "window_size": [768, 1024]}),
            presets: json!([{"name": "Clean", "description": ""}, {"name": "VHS Tape", "description": "Tape look"}, {"name": "Retro Mac", "description": ""}]),
            quotes: json!({"sets": [{"name": "English Default", "quote_count": 15, "language": "en"}], "current_set": 0, "glow_enabled": true}),
            menu: json!({"visible": true, "sets": [{"name": "Default Menu", "item_count": 5}], "background_contrast_enabled": true, "wordart_enabled": true, "glow_enabled": true, "ascii_source": "pyfiglet"}),
            recording: json!({"status": "recording", "duration": 3.5, "remaining": 56.5, "frame_count": 105, "error": "disk full"}),
            video: json!({"filename": "a/clip.mp4", "fps": 25.0, "total_frames": 100, "current_frame": 50, "is_playing": true, "duration": 4.0}),
            audio: json!({"track": "song.mp3", "playing": true, "volume": 0.5}),
            assets: json!([{"name": "lisa.jpg", "type": "image", "path": "lisa.jpg"}, {"name": "x.glsl", "type": "shader", "path": "shaders/x.glsl"}]),
            shader: json!({"name": "x.glsl", "card": {"name": "X", "description": "d", "controls": [
                {"uniform": "u_a", "label": "A", "type": "float", "min": 0.0, "max": 2.0, "default": 1.0},
                {"uniform": "u_b", "label": "B", "type": "int", "min": 1, "max": 9, "default": 3},
                {"uniform": "u_c", "label": "C", "type": "color", "default": [1.0, 0.0, 0.0]},
                {"uniform": "u_d", "label": "D", "type": "bool", "default": true}],
                "presets": {"p": {"name": "P", "parameters": {"u_a": 2.0}}}}, "values": {"u_a": 1.5}}),
            ..Default::default()
        };
        let mut st = all_open();
        let acts = run_frame(&snap, &specs, &mut st);
        assert!(acts.calls.is_empty(), "drawing alone must not send commands: {:?}", acts.calls);
        // A second frame (windows now have sizes) also stays quiet.
        let acts = run_frame(&snap, &specs, &mut st);
        assert!(acts.calls.is_empty(), "{:?}", acts.calls);
    }

    #[test]
    fn diffusion_controls_draw_quietly() {
        let specs = Specs::default();
        let mut snap = Snapshot::default();
        snap.view.dither_mode = dither_core::diffusion::FIRST_MODE + 2;
        snap.view.serpentine = false;
        snap.view.diffusion_strength = 0.4;
        let mut st = all_open();
        for _ in 0..2 {
            let acts = run_frame(&snap, &specs, &mut st);
            assert!(acts.calls.is_empty(), "{:?}", acts.calls);
        }
    }

    /// Every command the UI sends, with the parameters it sends, passes the real kernel's
    /// schemas; and the panels draw from the real services without sending anything.
    #[test]
    fn ui_commands_match_the_real_services() {
        use std::sync::Arc;
        let store: Arc<dyn crate::store::AssetStore> = Arc::new(crate::store::EmbeddedStore { files: &[] });
        let mut kernel = crate::build_kernel(&crate::config::Config::default(), store);
        kernel.pump(0.0);
        kernel.pump(0.016);
        let specs = Specs::from_kernel(&kernel);
        let wordart = super::overlay_menu::wordart_params(&json!({"glow_enabled": true}), "glow_radius", json!(2));
        let sent: Vec<(&str, dither_kernel::Value)> = vec![
            ("set_effect", json!({"name": "old_screen", "enabled": true})),
            ("set_effect_params", json!({"values": {"scanlines_mode": 1, "matrix_background_color": [0.1, 0.2, 0.3]}})),
            ("set_dither_mode", json!({"mode": 3})),
            ("set_dither_mode", json!({"mode": 16})),
            ("set_diffusion", json!({"serpentine": false})),
            ("set_diffusion", json!({"strength": 0.5})),
            ("cycle_dither_mode", json!({"step": -1})),
            ("set_pattern", json!({"id": 2})),
            ("set_palette_mode", json!({"mode": 0})),
            ("set_famous_palette", json!({"index": 1})),
            ("set_color_grade", json!({"base": 2})),
            ("set_color_grade", json!({"bits": 8})),
            ("set_adaptive_colors", json!({"count": 32})),
            ("calculate_adaptive_palette", json!({})),
            ("set_show_quote", json!({"visible": false})),
            ("set_easing", json!({"speed": 5.0})),
            ("set_scale", json!({"scale": 3})),
            ("set_pixel_size", json!({"width": 320, "height": 640})),
            ("reset_view", json!({})),
            ("toggle_fullscreen", json!({})),
            ("set_ui_visible", json!({"visible": false})),
            ("refresh_assets", json!({})),
            ("navigate_assets", json!({"direction": "random"})),
            ("load_asset", json!({"name": "shaders/x.glsl"})),
            ("set_shader_uniform", json!({"name": "u_a", "value": 1.0})),
            ("apply_shader_preset", json!({"name": "p"})),
            ("set_shader_input", json!({"channel": 1, "asset": "textures/example.jpg"})),
            ("set_shader_input", json!({"channel": 3, "asset": null})),
            ("add_asset", json!({"name": "a.png", "data": "iVBORw0KGgo=", "load": false})),
            ("apply_preset", json!({"name": "Clean"})),
            ("set_quote_set", json!({"name": "English Default"})),
            ("quote_control", json!({"action": "prev"})),
            ("quote_settings", json!({"enabled": true})),
            ("quote_settings", json!({"duration": 300})),
            ("quote_settings", json!({"order": "random"})),
            ("quote_settings", json!({"scroll_enabled": false})),
            ("quote_settings", json!({"scroll_speed": 2})),
            ("quote_settings", json!({"scroll_dwell": 60})),
            ("menu_set_visible", json!({"visible": true})),
            ("menu_navigate", json!({"direction": "down"})),
            ("menu_confirm", json!({})),
            ("menu_back", json!({})),
            ("menu_set", json!({"name": "Default Menu"})),
            ("menu_load_json", json!({"json": "[]"})),
            ("menu_settings", json!({"calendar": true})),
            ("menu_settings", json!({"autoplay": true, "autoplay_with_recording": false})),
            ("menu_settings", json!({"autoplay_speed": 60})),
            ("menu_settings", json!({"wordart": true})),
            ("menu_settings", json!({"refresh_header": true})),
            ("menu_settings", json!({"style": {"blink_period": 10}})),
            ("menu_settings", json!({"style": {"blink_mode": "text"}})),
            ("menu_settings", wordart),
            ("recording", json!({"action": "start"})),
            ("recording", json!({"action": "resume"})),
            ("recording", json!({"action": "open_folder"})),
            ("recording_settings", json!({"quality": "ultra"})),
            ("recording_settings", json!({"format": "gif"})),
            ("recording_settings", json!({"recording_mode": "frames"})),
            ("recording_settings", json!({"fps": 10})),
            ("recording_settings", json!({"max_duration": 300})),
            ("video_control", json!({"action": "seek", "time": 1.5})),
            ("video_control", json!({"action": "speed", "speed": 0.1})),
            ("video_control", json!({"action": "toggle_loop"})),
            ("audio_control", json!({"action": "toggle"})),
            ("audio_control", json!({"action": "stop"})),
            ("audio_control", json!({"action": "toggle_loop"})),
            ("set_volume", json!({"volume": 0.25})),
            ("quit", json!({})),
        ];
        for (method, params) in sent {
            let spec = kernel.command(method).unwrap_or_else(|| panic!("{method} is not a command"));
            spec.validate(params.clone()).unwrap_or_else(|e| panic!("{method} {params}: {e}"));
        }
        for (cmd, action) in
            [("recording", "pause"), ("recording", "stop"), ("video_control", "play"), ("video_control", "restart")]
        {
            assert!(specs.has_action(cmd, action), "{cmd} {action}");
        }

        let wants = Wants { assets: true, presets: true, quotes: true, video: true, recording: true };
        let snap = Snapshot::gather(&mut kernel, &specs, wants);
        assert!(!snap.presets.is_null() && !snap.quotes.is_null() && !snap.menu.is_null());
        assert!(
            !snap.recording.is_null()
                && !snap.recording_settings.is_null()
                && !snap.video.is_null()
                && !snap.audio.is_null()
        );
        assert_eq!(snap.recording_status().as_deref(), Some("stopped"));
        assert_eq!(snap.menu_visible(), Some(false));
        assert!(!super::quotes::sets(&snap.quotes).is_empty());
        let mut st = all_open();
        for _ in 0..2 {
            let acts = run_frame(&snap, &specs, &mut st);
            assert!(acts.calls.is_empty(), "{:?}", acts.calls);
        }
    }
}
