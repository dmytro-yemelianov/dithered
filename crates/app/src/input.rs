//! Keyboard and mouse (Python `ControlsManager` + `core/facade/input.py`). Every action is a
//! kernel command, so hotkeys, the UI, scripts and agents behave the same. The discrete
//! hotkeys come from the `keymap` service (editable, see `keymap.rs`); pan/zoom and the
//! overlay menu keys are fixed.

use std::sync::Arc;

use dither_kernel::{json, Value};
use eframe::egui::{self, Key, PointerButton};

use crate::host::Host;
use crate::services::assets::AssetService;
use crate::services::keymap::KeymapService;
use crate::services::state::{StateService, MAX_ZOOM, MIN_ZOOM};
use crate::store::AssetKind;
use crate::ui::Panel;

#[derive(Default)]
pub struct InputState {
    /// Mouse drag: the pointer position (points) the pan target already follows.
    drag: Option<egui::Pos2>,
    /// A two-finger gesture that started on the picture is in progress.
    pinch: bool,
}

/// The settings panel draws from the `keybindings` reply but has no kernel access, so the
/// host refreshes it here (only while the panel is open, and only when the bindings changed).
#[derive(Clone)]
struct KeymapView {
    version: u64,
    data: Arc<Value>,
}

fn view_id() -> egui::Id {
    egui::Id::new("dithergl.input.keymap_view")
}

fn suspend_id() -> egui::Id {
    egui::Id::new("dithergl.input.suspend_hotkeys")
}

/// The latest `keybindings` reply, for the Settings panel.
pub fn keymap_view(ctx: &egui::Context) -> Option<Arc<Value>> {
    ctx.data(|d| d.get_temp::<KeymapView>(view_id())).map(|v| v.data)
}

/// Turns the hotkeys off for this pass and the next: the Settings panel calls this every pass
/// while it waits for the key of a rebind, so that key is not also run.
pub fn suspend_hotkeys(ctx: &egui::Context) {
    let pass = ctx.cumulative_pass_nr();
    ctx.data_mut(|d| d.insert_temp(suspend_id(), pass));
}

fn hotkeys_suspended(ctx: &egui::Context) -> bool {
    let now = ctx.cumulative_pass_nr();
    ctx.data(|d| d.get_temp::<u64>(suspend_id())).is_some_and(|pass| pass + 1 >= now)
}

fn refresh_keymap_view(host: &mut Host, ctx: &egui::Context) {
    if !host.ui.is_open(Panel::Settings) {
        return;
    }
    let Some(version) = host.kernel.service::<KeymapService>().map(|k| k.version) else { return };
    if ctx.data(|d| d.get_temp::<KeymapView>(view_id())).is_some_and(|v| v.version == version) {
        return;
    }
    if let Ok(data) = host.kernel.call("keybindings", json!({})) {
        provide_keymap_view(ctx, version, data);
    }
}

pub(crate) fn provide_keymap_view(ctx: &egui::Context, version: u64, data: Value) {
    ctx.data_mut(|d| d.insert_temp(view_id(), KeymapView { version, data: Arc::new(data) }));
}

fn focus_id() -> egui::Id {
    egui::Id::new("dithergl.input.focus_held")
}

/// Whether the keys of this pass belong to the UI and must not run hotkeys: a text field has the
/// focus, or the Settings panel waits for the key of a rebind. egui drops the focus on Escape
/// before the host sees the key, so a field that had the focus after the last pass counts too:
/// that Escape leaves the field and must not quit the app.
fn keys_taken(ctx: &egui::Context) -> bool {
    let had_focus = ctx.data(|d| d.get_temp::<bool>(focus_id())).unwrap_or(false);
    ctx.wants_keyboard_input() || had_focus || hotkeys_suspended(ctx)
}

/// Remembers whether the UI holds the keyboard focus, for the next [`handle`]. Call it once the
/// UI is drawn.
pub fn after_ui(ctx: &egui::Context) {
    let focus = ctx.wants_keyboard_input();
    ctx.data_mut(|d| d.insert_temp(focus_id(), focus));
}

pub fn handle(host: &mut Host, ctx: &egui::Context) {
    refresh_keymap_view(host, ctx);
    let keys_taken = keys_taken(ctx);
    let menu_visible = host.ui.menu_visible;

    // Overlay menu keys take precedence while it is shown.
    if menu_visible && !keys_taken {
        let (up, down, enter) =
            ctx.input(|i| (i.key_pressed(Key::PageUp), i.key_pressed(Key::PageDown), i.key_pressed(Key::Enter)));
        if up {
            host.send(ctx, "menu_navigate", json!({"direction": "up"}));
        }
        if down {
            host.send(ctx, "menu_navigate", json!({"direction": "down"}));
        }
        if enter {
            host.send(ctx, "menu_confirm", json!({}));
        }
    }

    if !keys_taken {
        // The discrete hotkeys (spec §2.2), as bound in the keymap service: exact modifiers,
        // first matching action in display order, key repeats ignored.
        let fired: Vec<(&'static str, Value)> = match host.kernel.service::<KeymapService>() {
            Some(km) => ctx.input(|i| {
                i.events
                    .iter()
                    .filter_map(|e| match e {
                        egui::Event::Key { key, pressed: true, repeat: false, modifiers, .. } => {
                            km.keymap.lookup(*modifiers, *key).map(|a| (a.command, a.params.clone()))
                        }
                        _ => None,
                    })
                    .collect()
            }),
            None => Vec::new(),
        };
        for (command, params) in fired {
            host.send(ctx, command, params);
        }
        continuous_keys(host, ctx);
    }
    mouse(host, ctx);
}

/// Pan and zoom keys, polled every frame while held (spec §2.3). Ctrl slows down (×0.2),
/// Shift speeds up (×5).
fn continuous_keys(host: &mut Host, ctx: &egui::Context) {
    let (dt, m, keys) = ctx.input(|i| {
        let held = |a: Key, b: Key| i.key_down(a) || i.key_down(b);
        let keys = [
            held(Key::W, Key::ArrowUp),
            held(Key::S, Key::ArrowDown),
            held(Key::A, Key::ArrowLeft),
            held(Key::D, Key::ArrowRight),
            i.key_down(Key::Minus),
            i.key_down(Key::Equals) || i.key_down(Key::Plus),
        ];
        (i.stable_dt.min(0.1), i.modifiers, keys)
    });
    if !keys.iter().any(|k| *k) {
        return;
    }
    let mult = if m.ctrl {
        0.2
    } else if m.shift {
        5.0
    } else {
        1.0
    };
    let zoom = host.kernel.service::<StateService>().map(|s| s.view.target_zoom).unwrap_or(1.0);
    // The pan is in image units: scaled by the zoom, the keys move the picture at one speed on
    // screen (Python divided, so close-ups raced away).
    let step = dt * mult * zoom;
    let (mut dx, mut dy) = (0.0, 0.0);
    if keys[0] {
        dy += step;
    }
    if keys[1] {
        dy -= step;
    }
    if keys[2] {
        dx += step;
    }
    if keys[3] {
        dx -= step;
    }
    if dx != 0.0 || dy != 0.0 {
        host.send(ctx, "pan", json!({"dx": dx, "dy": dy}));
    }
    if keys[4] {
        host.send(ctx, "zoom", json!({"factor": 1.0 + 2.0 * dt * mult}));
    }
    if keys[5] {
        host.send(ctx, "zoom", json!({"factor": 1.0 / (1.0 + 2.0 * dt * mult)}));
    }
}

/// Drag to pan, wheel or pinch to zoom (spec §3). The drag maps mouse points to canvas pixels with the
/// canvas's real on-screen scale, so the image follows the pointer at any window size or DPI.
/// Wheel up magnifies (the Python app had it reversed) and horizontal-only scrolls are ignored.
fn mouse(host: &mut Host, ctx: &egui::Context) {
    let pointer = ctx.input(|i| i.pointer.interact_pos());
    // egui only knows this pass's side panels once they are drawn, so those (the menu bar and the
    // touch layout's tabs and sheet) are recognised by the area they left free in the last pass.
    let over_ui = ctx.is_pointer_over_area()
        || ctx.wants_pointer_input()
        || pointer.is_some_and(|p| !host.ui.canvas_rect.contains(p));
    if touch_gestures(host, ctx, over_ui) {
        return;
    }
    let (press, down, release, pos, wheel) = ctx.input(|i| {
        (
            i.pointer.button_pressed(PointerButton::Primary),
            i.pointer.button_down(PointerButton::Primary),
            i.pointer.button_released(PointerButton::Primary),
            i.pointer.interact_pos(),
            wheel_zoom(&i.events),
        )
    });
    if press && !over_ui {
        host_input(host).drag = pos;
    }
    if release || !down {
        host_input(host).drag = None;
    }
    if let (Some(from), Some(to)) = (host_input(host).drag, pos) {
        if from != to {
            host_input(host).drag = Some(to);
            let Some(view) = CanvasView::of(host) else { return };
            let [dx, dy] = pan_for(view.fraction(to - from), view.zoom, view.image_aspect, view.canvas_aspect);
            host.send(ctx, "pan", json!({"dx": dx, "dy": dy}));
        }
    }
    if let Some(factor) = wheel.filter(|_| !over_ui) {
        host.send(ctx, "zoom", json!({"factor": factor.clamp(0.01, 100.0)}));
    }
}

/// What the pointer mapping needs to know about the picture on screen.
struct CanvasView {
    zoom: f32,
    image_aspect: f32,
    canvas_aspect: f32,
    /// Canvas size on screen, in points.
    size: egui::Vec2,
}

impl CanvasView {
    fn of(host: &Host) -> Option<Self> {
        let v = &host.kernel.service::<StateService>()?.view;
        let pixels = egui::vec2(v.pixel_width.max(1) as f32, v.pixel_height.max(1) as f32);
        let canvas_aspect = pixels.x / pixels.y;
        // A shader asset fills the canvas; images are fitted into it.
        let shader = host.kernel.service::<AssetService>().and_then(|a| a.current.as_ref());
        let shader = shader.is_some_and(|c| c.kind == AssetKind::Shader);
        Some(Self {
            zoom: v.target_zoom,
            image_aspect: if shader { canvas_aspect } else { v.image_aspect },
            canvas_aspect,
            size: pixels * host.canvas_scale_points.max(1e-3),
        })
    }

    /// A distance on screen (points) as a fraction of the canvas.
    fn fraction(&self, d: egui::Vec2) -> [f32; 2] {
        [d.x / self.size.x, d.y / self.size.y]
    }
}

/// Two fingers on the picture zoom it around the point between them and move it; a trackpad pinch
/// zooms around the pointer. Returns whether two fingers are down, in which case the pointer
/// (egui reports the first finger as one) must not also drag the picture.
fn touch_gestures(host: &mut Host, ctx: &egui::Context, over_ui: bool) -> bool {
    // A tap on the picture brings a hidden interface back: there is no F1 key on a phone.
    if host.ui.touch && !host.ui.interface_visible && ctx.input(|i| i.pointer.primary_clicked()) {
        host.send(ctx, "set_ui_visible", json!({"visible": true}));
    }
    let (multi, touching, trackpad, pointer) =
        ctx.input(|i| (i.multi_touch(), i.any_touches(), trackpad_zoom(&i.events), i.pointer.latest_pos()));
    let Some(m) = multi else {
        host_input(host).pinch = false;
        // Safari also reports a two-finger touch as a trackpad pinch; `multi_touch` covers that.
        if let (Some(factor), Some(at)) = (trackpad.filter(|_| !touching && !over_ui), pointer) {
            pinch(host, ctx, at, factor, egui::Vec2::ZERO);
        }
        return false;
    };
    let input = host_input(host);
    // The first finger decides: on the picture it has started a drag.
    input.pinch |= input.drag.is_some() || !over_ui;
    input.drag = None;
    if input.pinch {
        pinch(host, ctx, m.center_pos, m.zoom_delta, m.translation_delta);
    }
    true
}

/// Magnifies the picture by `factor` around `at` and moves it by `moved` (both in points).
fn pinch(host: &mut Host, ctx: &egui::Context, at: egui::Pos2, factor: f32, moved: egui::Vec2) {
    let Some(view) = CanvasView::of(host) else { return };
    let zoom = (view.zoom / factor.max(1e-3)).clamp(MIN_ZOOM, MAX_ZOOM);
    let centre = view.fraction(at - host.canvas_centre);
    let around = pan_for_zoom(centre, view.zoom, zoom, view.image_aspect, view.canvas_aspect);
    let shift = pan_for(view.fraction(moved), zoom, view.image_aspect, view.canvas_aspect);
    if zoom != view.zoom {
        host.send(ctx, "set_zoom", json!({"zoom": zoom}));
    }
    let (dx, dy) = (around[0] + shift[0], around[1] + shift[1]);
    if dx != 0.0 || dy != 0.0 {
        host.send(ctx, "pan", json!({"dx": dx, "dy": dy}));
    }
}

/// The pan that keeps the picture still at `at` (from the canvas centre, as a fraction of the
/// canvas, y down) while the zoom goes from `from` to `to`.
fn pan_for_zoom(at: [f32; 2], from: f32, to: f32, image_aspect: f32, canvas_aspect: f32) -> [f32; 2] {
    pan_for(at, to - from, image_aspect, canvas_aspect)
}

/// The magnification asked for by trackpad pinches in this pass, if any.
fn trackpad_zoom(events: &[egui::Event]) -> Option<f32> {
    let factor: f32 = events.iter().map(|e| if let egui::Event::Zoom(f) = e { *f } else { 1.0 }).product();
    (factor != 1.0).then_some(factor)
}

/// The pan that moves the picture by `moved` (a fraction of the canvas, y down) on screen. The
/// inverse of the mapping in `fragment_shader.glsl`: letterbox, then zoom, then pan.
fn pan_for(moved: [f32; 2], zoom: f32, image_aspect: f32, canvas_aspect: f32) -> [f32; 2] {
    let ratio = image_aspect.max(1e-3) / canvas_aspect.max(1e-3);
    // The part of the canvas the image covers at zoom 1.
    let fit = if ratio > 1.0 { [1.0, 1.0 / ratio] } else { [ratio, 1.0] };
    [-moved[0] * zoom / fit[0], moved[1] * zoom / fit[1]]
}

/// Trackpad or pixel-precise wheel movement (points) that counts as one notch.
const POINTS_PER_NOTCH: f32 = 50.0;

/// The zoom factor for this pass's wheel events, if any: 10% per notch, up magnifies. Trackpads
/// send many small movements, so the factor follows the amount. Horizontal scrolling (also with
/// Shift, as in egui) does not zoom.
fn wheel_zoom(events: &[egui::Event]) -> Option<f32> {
    let notches: f32 = events
        .iter()
        .map(|e| match e {
            egui::Event::MouseWheel { delta, unit, modifiers } if !modifiers.shift => match unit {
                egui::MouseWheelUnit::Point => delta.y / POINTS_PER_NOTCH,
                egui::MouseWheelUnit::Line | egui::MouseWheelUnit::Page => delta.y,
            },
            _ => 0.0,
        })
        .sum();
    (notches != 0.0).then(|| 1.1f32.powf(-notches))
}

fn host_input(host: &mut Host) -> &mut InputState {
    host.input_mut()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hotkey_suspension_lasts_one_pass_after_the_last_call() {
        let ctx = egui::Context::default();
        let pass = |f: &dyn Fn(&egui::Context) -> bool| {
            let mut out = false;
            let _ = ctx.run(egui::RawInput::default(), |ctx| out = f(ctx));
            out
        };
        assert!(!pass(&hotkeys_suspended));
        assert!(pass(&|ctx| {
            suspend_hotkeys(ctx);
            hotkeys_suspended(ctx)
        }));
        // The next pass (the host reads keys before the panel draws) is still suspended ...
        assert!(pass(&hotkeys_suspended));
        // ... and then it expires, e.g. when the panel closed during a rebind.
        assert!(!pass(&hotkeys_suspended));
    }

    #[test]
    fn escape_that_leaves_a_text_field_is_not_a_hotkey() {
        let ctx = egui::Context::default();
        let mut text = String::new();
        let mut pass = |focus: bool, escape: bool| {
            let mut input = egui::RawInput::default();
            if escape {
                input.events.push(egui::Event::Key {
                    key: Key::Escape,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers::NONE,
                });
            }
            let mut taken = false;
            let _ = ctx.run(input, |ctx| {
                taken = keys_taken(ctx); // the host reads the keys before it draws the UI
                egui::CentralPanel::default().show(ctx, |ui| {
                    let field = ui.text_edit_singleline(&mut text);
                    if focus {
                        field.request_focus();
                    }
                });
                after_ui(ctx);
            });
            taken
        };
        assert!(!pass(true, false), "nothing has the focus yet");
        assert!(pass(false, true), "this Escape only leaves the field");
        assert!(!pass(false, true), "the next Escape is a hotkey again");
    }

    /// Image coordinates at a canvas point (y down), as `fragment_shader.glsl` computes them.
    fn image_uv(at: [f32; 2], zoom: f32, pan: [f32; 2], image_aspect: f32, canvas_aspect: f32) -> [f32; 2] {
        let mut uv = [at[0], 1.0 - at[1]];
        if image_aspect > canvas_aspect {
            uv[1] = (uv[1] - 0.5) / (canvas_aspect / image_aspect) + 0.5;
        } else {
            uv[0] = (uv[0] - 0.5) / (image_aspect / canvas_aspect) + 0.5;
        }
        [(uv[0] - 0.5) * zoom + 0.5 + pan[0], (uv[1] - 0.5) * zoom + 0.5 + pan[1]]
    }

    #[test]
    fn the_picture_follows_the_pointer_at_any_zoom_and_aspect() {
        let (from, to) = ([0.4f32, 0.3f32], [0.55f32, 0.7f32]);
        for zoom in [0.1, 0.25, 1.0, 3.0] {
            for (image, canvas) in [(1.0, 1.0), (1.78, 0.75), (0.6, 1.33)] {
                let d = pan_for([to[0] - from[0], to[1] - from[1]], zoom, image, canvas);
                let before = image_uv(from, zoom, [0.0, 0.0], image, canvas);
                let after = image_uv(to, zoom, d, image, canvas);
                for i in 0..2 {
                    assert!((before[i] - after[i]).abs() < 1e-4, "zoom {zoom}, {image}/{canvas}: {before:?} {after:?}");
                }
            }
        }
    }

    #[test]
    fn a_pinch_keeps_the_picture_under_the_fingers() {
        let at = [0.7f32, 0.2f32];
        for (from, to) in [(1.0, 0.5), (0.3, 0.9), (2.0, 2.0)] {
            for (image, canvas) in [(1.0, 1.0), (1.78, 0.75), (0.6, 1.33)] {
                let pan = pan_for_zoom([at[0] - 0.5, at[1] - 0.5], from, to, image, canvas);
                let before = image_uv(at, from, [0.0, 0.0], image, canvas);
                let after = image_uv(at, to, pan, image, canvas);
                for i in 0..2 {
                    assert!(
                        (before[i] - after[i]).abs() < 1e-4,
                        "{from}->{to}, {image}/{canvas}: {before:?} {after:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn trackpad_pinches_multiply() {
        assert_eq!(trackpad_zoom(&[egui::Event::Zoom(2.0), egui::Event::Zoom(1.5)]), Some(3.0));
        assert_eq!(trackpad_zoom(&[egui::Event::PointerGone]), None);
    }

    #[test]
    fn wheel_zoom_follows_the_amount_scrolled() {
        use egui::MouseWheelUnit::{Line, Point};
        let wheel =
            |unit, x: f32, y: f32, modifiers| egui::Event::MouseWheel { unit, delta: egui::vec2(x, y), modifiers };
        let none = egui::Modifiers::NONE;
        let near = |a: Option<f32>, b: f32| assert!((a.unwrap() - b).abs() < 1e-4, "{a:?} != {b}");
        near(wheel_zoom(&[wheel(Line, 0.0, 1.0, none)]), 1.0 / 1.1); // one notch up magnifies by 10%
        near(wheel_zoom(&[wheel(Line, 0.0, -2.0, none)]), 1.1 * 1.1);
        // A trackpad swipe: 40 small events add up to a moderate zoom, not to 1.1^40.
        let swipe: f32 = (0..40).map(|_| wheel_zoom(&[wheel(Point, 0.0, -5.0, none)]).unwrap()).product();
        assert!((1.2..2.0).contains(&swipe), "{swipe}");
        assert_eq!(wheel_zoom(&[wheel(Line, 1.0, 0.0, none)]), None, "horizontal scrolling");
        assert_eq!(wheel_zoom(&[wheel(Line, 0.0, 1.0, egui::Modifiers::SHIFT)]), None, "Shift scrolls sideways");
        assert_eq!(wheel_zoom(&[]), None);
    }

    #[test]
    fn keymap_view_round_trips_through_egui_memory() {
        let ctx = egui::Context::default();
        assert!(keymap_view(&ctx).is_none());
        provide_keymap_view(&ctx, 3, json!({"actions": []}));
        assert_eq!(*keymap_view(&ctx).unwrap(), json!({"actions": []}));
    }
}
