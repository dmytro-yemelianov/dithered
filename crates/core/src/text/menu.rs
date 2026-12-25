//! The retro overlay menu: menu sets, navigation and the canvas-sized menu texture (port of
//! `modules/manager_menu.py`, `menu_sets_default.py`, `menu_sets_demo.py` and
//! `utils/font.py::create_menu_texture`).
//!
//! # Model
//! A [`MenuSet`] has top-level `items`, `submenus` (label → item list, or a text article) and
//! `options` (label → values cycled with Enter). [`MenuSystem`] holds the sets, the visible item
//! list, the cursor, a stack of parent levels, the blink timer and autoplay. Submenus are looked
//! up by label at any depth (one flat map per set).
//!
//! Keys (the app routes these only while the menu is visible): PageUp → [`MenuSystem::navigate_up`],
//! PageDown → [`MenuSystem::navigate_down`], Enter → [`MenuSystem::confirm`]. Confirm on:
//! - an item with option values: cycles to the next value ([`MenuAction::OptionChanged`]);
//! - an item with a submenu: enters it ([`MenuAction::EnteredSubmenu`]);
//! - an item with a text article: opens it ([`MenuAction::OpenedText`]); PageUp/PageDown then
//!   scroll a page, and the only item is `BACK`;
//! - a label containing "quit"/"exit" (or Ukrainian "вийти"/"вихід"), case-insensitive:
//!   [`MenuAction::Quit`], which the app executes by closing;
//! - a label containing "resume"/"back" (or "продовжити"/"назад"): goes back one level
//!   ([`MenuAction::Back`]) or, at the top level, hides the menu ([`MenuAction::Closed`]);
//! - anything else: [`MenuAction::Selected`], for the app to act on (no built-in effect).
//!
//! # Texture
//! [`render_menu_items`] draws the item list into a `canvas_w × canvas_h` transparent image that
//! the renderer draws 1:1 over the canvas: no background box, glyphs only, menu box width
//! `max(200, min(floor(W*0.7), 600, W-80))`, items left-aligned at `box_x0 + 20`, long labels
//! wrapped (`textwrap` rules, continuation lines indented 6 px), `>`/`<` arrows on the selected
//! item, vertically centred unless an ASCII header is drawn at the top. With the default
//! `invert` blink the selected label alternates between palette colours 14 and 15.
//! [`render_text_leaf`] draws an open text article with a `BACK --More--(NN%)` line.
//!
//! # Differences from the Python version
//! - **No float box width.** Python used `W*0.7` as a float, which made numpy indexing raise for
//!   canvas widths 286–857, so the menu was invisible there (including 320×240). The port uses
//!   `floor(W*7/10)`.
//! - **Inline option values are shown** as `LABEL < VALUE >` (the evident intent). Python passed
//!   the values without their indices, so the suffix never appeared. Disable with
//!   [`MenuStyle::inline_options`].
//! - **Text articles work.** Python stored `{"type":"text"}` submenus but did nothing on Enter;
//!   the renderer's article mode was unreachable. The port follows the original manager: the
//!   article opens with a lone `BACK` item and PageUp/PageDown scroll a page. It uses one
//!   page-size formula for paging and drawing (the original used two that disagreed), and draws
//!   no ASCII header over the article.
//! - **Ukrainian keywords.** "назад"/"продовжити" act as back/resume and "вийти"/"вихід" as quit.
//!   Python matched English substrings only, so the Ukrainian sets' НАЗАД / ВИЙТИ did nothing.
//! - **Submenus take precedence over keywords.** Python ran the keyword action and then also
//!   entered the submenu. Labels such as "BACKGROUND" with a submenu now only enter it.
//! - **WordArt master switch.** The glow/shadow/extrude layers apply only while
//!   [`MenuSystem::wordart_enabled`] is on, matching the panel (which shows those checkboxes as
//!   checked only when WordArt is on) and the original manager. Python applied them regardless.
//! - **Autoplay never quits.** Python's random autoplay could select QUIT and close the app. Here
//!   it skips quit items. It runs at the fixed 60 ticks per second like the blink timer.
//! - The panel Confirm button's extra pop after landing on `BACK`/`НАЗАД` (a double pop) is gone.
//!   [`MenuSystem::select`] is the button and [`MenuSystem::confirm`] the Enter key.
//! - **"Load From File" parses the file.** [`MenuSet::parse_json`] accepts a list of set objects.
//!   Python treated `modern_dither/assets/menus.json`'s top-level list as plain items and showed
//!   stringified dicts. Those six sets are bundled as [`MenuSet::bundled_file_sets`].
//! - Not ported: the `applied_active` underline (never set), background-contrast modes (never
//!   passed to the renderer), and "Auto-play + Record" recording (only a flag; kept as
//!   [`MenuSystem::autoplay_with_recording`]).

use std::collections::HashMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::ascii::{calendar_lines, generate_header, CivilDate, HeaderConfig};
use super::colors::OverlayColors;
use super::font::{draw_text, Fill, WordArt, ADVANCE, GLYPH_HEIGHT};
use super::quotes::{MAX_TICKS_PER_UPDATE, STRIP_HEIGHT, TICKS_PER_SECOND};
use super::wrap::{split_lines, wrap};
use crate::rng::Rng;
use crate::RgbaImage;

const PADDING_X: i64 = 8;
const PADDING_Y: i64 = 6;
/// Gap between wrapped lines of one item, and between header lines.
const WRAP_GAP: i64 = 2;
/// Text inset from the box edge: padding plus room for the `>` arrow.
const TEXT_INSET: i64 = PADDING_X + 2 * ADVANCE as i64;
const CH: i64 = GLYPH_HEIGHT as i64;
const ADV: i64 = ADVANCE as i64;

// ---------------------------------------------------------------------------------------------
// Menu sets
// ---------------------------------------------------------------------------------------------

/// What an item opens.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Submenu {
    /// A nested item list.
    Items(Vec<String>),
    /// A text article (`{"type": "text", "text": ...}`).
    Text(String),
}

/// A menu definition (`MenuSet`). Build it from Python-format JSON with [`MenuSet::parse_json`] or
/// [`MenuSet::from_value`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MenuSet {
    pub name: String,
    pub description: String,
    pub language: String,
    pub author: String,
    pub version: String,
    pub items: Vec<String>,
    /// Label → submenu, looked up at any depth.
    pub submenus: HashMap<String, Submenu>,
    /// Label → values cycled by Enter.
    pub options: HashMap<String, Vec<String>>,
    /// Identifier for [`MenuSystem::select_set_by_name`]; the set name for module sets.
    pub filename: String,
}

fn py_str(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

impl MenuSet {
    /// The two sets the Python app registers at startup: "Default Menu" (RESUME, LOAD GAME,
    /// SAVE GAME, OPTIONS, QUIT TO DESKTOP) and "Demo Minimal Menu" (RESUME, OPTIONS → [GRAPHICS,
    /// AUDIO, BACK], BACK).
    pub fn bundled() -> Vec<MenuSet> {
        Self::parse_json(include_str!("../../data/text/menu_sets.json")).expect("bundled menu_sets.json is valid")
    }

    /// The six Ukrainian sets in `modern_dither/assets/menus.json` (the "Load From File" target),
    /// including the text articles of "Свята та події 15 серпня 2025".
    pub fn bundled_file_sets() -> Vec<MenuSet> {
        Self::parse_json(include_str!("../../data/text/menu_file_sets.json"))
            .expect("bundled menu_file_sets.json is valid")
    }

    /// Builds a set from a JSON object (`MenuSet.from_dict`). `None` if it is not an object or
    /// has no items. Missing fields get Python's defaults; non-string items are stringified.
    pub fn from_value(v: &Value) -> Option<MenuSet> {
        let o = v.as_object()?;
        let s = |k: &str, d: &str| o.get(k).map(py_str).unwrap_or_else(|| d.to_string());
        let items: Vec<String> = o.get("items")?.as_array()?.iter().map(py_str).collect();
        if items.is_empty() {
            return None;
        }
        let mut submenus = HashMap::new();
        for (k, v) in o.get("submenus").and_then(Value::as_object).into_iter().flatten() {
            match v {
                Value::Array(a) => {
                    submenus.insert(k.clone(), Submenu::Items(a.iter().map(py_str).collect()));
                }
                Value::Object(t) if t.get("type").and_then(Value::as_str) == Some("text") => {
                    submenus.insert(k.clone(), Submenu::Text(t.get("text").map(py_str).unwrap_or_default()));
                }
                _ => {}
            }
        }
        let options = o
            .get("options")
            .and_then(Value::as_object)
            .into_iter()
            .flatten()
            .filter_map(|(k, v)| Some((k.clone(), v.as_array()?.iter().map(py_str).collect())))
            .collect();
        let name = s("name", "Unnamed Menu");
        Some(MenuSet {
            filename: o.get("filename").map(py_str).unwrap_or_else(|| name.clone()),
            name,
            description: s("description", ""),
            language: s("language", "en"),
            author: s("author", ""),
            version: s("version", "1.0"),
            items,
            submenus,
            options,
        })
    }

    /// Parses menu sets from JSON text: `{"sets": [...]}`, a single set object, a list of set
    /// objects, or a plain list of item labels (one unnamed set, blank labels dropped). Sets
    /// without items are dropped.
    pub fn parse_json(json: &str) -> Result<Vec<MenuSet>, serde_json::Error> {
        let v: Value = serde_json::from_str(json.trim_start_matches('\u{feff}'))?;
        Ok(match &v {
            Value::Object(o) if o.contains_key("sets") => {
                o["sets"].as_array().into_iter().flatten().filter_map(MenuSet::from_value).collect()
            }
            Value::Object(_) => MenuSet::from_value(&v).into_iter().collect(),
            Value::Array(a) if a.iter().any(Value::is_object) => a.iter().filter_map(MenuSet::from_value).collect(),
            Value::Array(a) => {
                let items: Vec<Value> =
                    a.iter().map(py_str).filter(|s| !s.trim().is_empty()).map(Value::String).collect();
                MenuSet::from_value(&serde_json::json!({ "items": items })).into_iter().collect()
            }
            _ => Vec::new(),
        })
    }
}

// ---------------------------------------------------------------------------------------------
// Texture rendering
// ---------------------------------------------------------------------------------------------

/// How the selected item blinks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum BlinkMode {
    /// Arrows only, no blink.
    Off,
    /// Redraws the label in the highlight colour on the blink phase (no visible change; kept
    /// because Python has it).
    Text,
    /// Label alternates between the highlight colour (phase 0) and the text colour (phase 1).
    #[default]
    Invert,
}

/// Everything [`render_menu_items`] needs besides the canvas and colours.
#[derive(Debug, Clone, Copy)]
pub struct MenuItemsView<'a> {
    /// Display labels (with any `< VALUE >` suffix already applied).
    pub items: &'a [String],
    /// Selected index; out of range means nothing is selected.
    pub selected: usize,
    /// Blink phase 1 (true) or 0.
    pub blink_on: bool,
    pub blink_mode: BlinkMode,
    /// Vertical gap between items in pixels (negative counts as 0).
    pub line_gap: i32,
    /// Foreground uses the 15 → 8 palette gradient instead of the solid text/highlight colours.
    pub gradient: bool,
    /// ASCII header lines drawn top-left at y = 0 (empty: none, menu centred vertically).
    pub header: &'a [String],
    pub wordart: &'a WordArt,
}

/// Everything [`render_text_leaf`] needs besides the canvas and colours.
#[derive(Debug, Clone, Copy)]
pub struct TextLeafView<'a> {
    pub text: &'a str,
    /// First visible wrapped line (clamped).
    pub scroll: usize,
    /// Whether the BACK line is selected (it always is in the menu).
    pub selected: bool,
    /// The menu line gap (part of the BACK area height).
    pub line_gap: i32,
    /// Extra spacing between article lines.
    pub leaf_line_gap: i32,
    pub gradient: bool,
    pub wordart: &'a WordArt,
}

fn fill(gradient: bool, solid: [u8; 3], colors: &OverlayColors) -> Fill {
    if gradient {
        Fill::Gradient { top: colors.clamp_index(15), bottom: colors.clamp_index(8) }
    } else {
        Fill::Solid(solid)
    }
}

/// Menu box width: `max(200, min(floor(W * 0.7), 600, W - 80))`.
pub fn menu_box_width(canvas_w: u32) -> i64 {
    let w = i64::from(canvas_w);
    200.max((w * 7 / 10).min(600).min(w - 80))
}

/// Characters per wrapped item line for a canvas width.
fn item_chars_per_line(canvas_w: u32) -> usize {
    ((menu_box_width(canvas_w) - PADDING_X * 2 - ADV * 2).div_euclid(ADV)).max(1) as usize
}

/// Renders the item list (`create_menu_texture`, item mode) into a transparent
/// `canvas_w × canvas_h` image.
pub fn render_menu_items(view: &MenuItemsView, canvas_w: u32, canvas_h: u32, colors: &OverlayColors) -> RgbaImage {
    let (w, h) = (i64::from(canvas_w), i64::from(canvas_h));
    let mut img = RgbaImage::new(canvas_w, canvas_h);
    let text = colors.text();
    let hi = colors.highlight();
    let line_gap = i64::from(view.line_gap.max(0));
    let wa = view.wordart;

    let box_w = menu_box_width(canvas_w);
    let maxc = item_chars_per_line(canvas_w);
    // Height estimate (default TextWrapper: tabs expanded, whitespace normalised), used only
    // for vertical centring.
    let (mut est_lines, mut est_gap) = (0i64, 0i64);
    for item in view.items {
        let n = wrap(item, maxc, true, true).len().max(1) as i64;
        est_lines += n;
        est_gap += (n - 1) * WRAP_GAP;
    }
    let items_h = est_lines * CH + est_gap + (view.items.len() as i64 - 1).max(0) * line_gap;
    let has_header = !view.header.is_empty();
    let n_hdr = view.header.len() as i64;
    let hdr_h = if has_header { n_hdr * CH + (n_hdr - 1) * WRAP_GAP } else { 0 };
    let box_h = hdr_h + if has_header { line_gap } else { 0 } + items_h + PADDING_Y * 2;
    let box_x0 = ((w - box_w).div_euclid(2)).max(0);
    let box_y0 = if has_header { 0 } else { ((h - box_h).div_euclid(2)).max(0) };
    let box_x1 = w.min(box_x0 + box_w);
    let tx = box_x0 + TEXT_INSET;

    let mut y = if has_header { 0 } else { box_y0 + PADDING_Y };
    if has_header {
        for line in view.header {
            draw_text(&mut img, line, tx, y, fill(view.gradient, text, colors), wa, colors);
            y += CH + WRAP_GAP;
        }
        y += line_gap;
    }

    for (idx, item) in view.items.iter().enumerate() {
        let selected = idx == view.selected;
        let top = if selected { hi } else { text };
        let mut lines = wrap(item, maxc, false, false);
        if lines.is_empty() {
            lines.push(item.clone());
        }
        for (li, line) in lines.iter().enumerate() {
            let x = if li == 0 { tx } else { tx + ADV };
            let col = if li == 0 { top } else { text };
            draw_text(&mut img, line, x, y + li as i64 * (CH + WRAP_GAP), fill(view.gradient, col, colors), wa, colors);
        }
        if selected {
            match view.blink_mode {
                BlinkMode::Invert if view.blink_on => {
                    draw_text(&mut img, &lines[0], tx, y, fill(view.gradient, text, colors), wa, colors);
                }
                BlinkMode::Text if view.blink_on => {
                    draw_text(&mut img, &lines[0], tx, y, fill(view.gradient, top, colors), wa, colors);
                }
                _ => {}
            }
            draw_text(&mut img, ">", box_x0 + PADDING_X, y, fill(view.gradient, top, colors), wa, colors);
            draw_text(&mut img, "<", box_x1 - PADDING_X - ADV, y, fill(view.gradient, top, colors), wa, colors);
        }
        y += lines.len() as i64 * (CH + WRAP_GAP) + line_gap;
    }
    img
}

/// Space reserved at the bottom of an article for the quote strip, plus a margin.
const LEAF_RESERVED_BOTTOM: i64 = STRIP_HEIGHT as i64 + PADDING_Y;

/// Characters per article line for a canvas width.
fn leaf_chars_per_line(canvas_w: u32) -> usize {
    ((i64::from(canvas_w) - TEXT_INSET - PADDING_X).div_euclid(ADV)).max(1) as usize
}

/// Article lines per page for a canvas height.
pub fn leaf_page_lines(canvas_h: u32, line_gap: i32, leaf_line_gap: i32) -> usize {
    let back_area = CH + i64::from(line_gap.max(0));
    let spacing = CH + i64::from(leaf_line_gap.max(0));
    let avail = i64::from(canvas_h) - PADDING_Y - back_area - LEAF_RESERVED_BOTTOM - PADDING_Y;
    avail.div_euclid(spacing).max(1) as usize
}

/// Wraps an article for a canvas width. Box-drawing frame lines (starting with `╔ ║ ╚ ═`) are
/// re-flowed to the full line width, blank paragraphs become empty lines, the rest is wrapped.
pub fn leaf_lines(text: &str, canvas_w: u32) -> Vec<String> {
    let maxc = leaf_chars_per_line(canvas_w);
    let rep = |c: char, n: i64| c.to_string().repeat(n.max(0) as usize);
    let m = maxc as i64;
    let mut out = Vec::new();
    for para in split_lines(text) {
        let s = para.trim();
        let Some(first) = s.chars().next() else {
            out.push(String::new());
            continue;
        };
        if !"╔║╚═".contains(first) {
            out.extend(wrap(para, maxc, true, false));
            continue;
        }
        if s.starts_with('╔') && s.ends_with('╗') {
            let p: Vec<char> = para.chars().collect();
            let start = p.iter().position(|&c| c == '═').map_or(0, |i| i + 1);
            let end = p.iter().rposition(|&c| c == '═');
            let title = match end {
                Some(end) if end > start => {
                    p[start..end].iter().collect::<String>().trim_matches('═').trim().to_string()
                }
                _ => String::new(),
            };
            if title.is_empty() {
                out.push(format!("╔{}╗", rep('═', m - 2)));
            } else {
                let pad = ((m - title.chars().count() as i64 - 4).div_euclid(2)).max(0);
                out.push(format!("╔{} {title} {}╗", rep('═', pad), rep('═', pad)));
            }
        } else if s.starts_with('║') {
            let sc: Vec<char> = s.chars().collect();
            let content: String = if sc.len() > 2 {
                sc[1..sc.len() - 1].iter().collect::<String>().trim().to_string()
            } else {
                String::new()
            };
            if content.is_empty() {
                out.push(format!("║{}║", rep(' ', m - 2)));
            } else {
                let len = content.chars().count() as i64;
                let pad = ((m - len - 2).div_euclid(2)).max(0);
                out.push(format!("║{}{content}{}║", rep(' ', pad), rep(' ', m - len - pad - 2)));
            }
        } else if s.starts_with('╚') && s.ends_with('╝') {
            out.push(format!("╚{}╝", rep('═', m - 2)));
        } else {
            out.extend(wrap(para, maxc, true, false));
        }
    }
    out
}

/// Renders an open text article (`create_menu_texture`, text-leaf mode): the visible page from
/// the top-left and a `BACK` line above the quote strip area showing `--More--(NN%)` or `(END)`.
pub fn render_text_leaf(view: &TextLeafView, canvas_w: u32, canvas_h: u32, colors: &OverlayColors) -> RgbaImage {
    let (w, h) = (i64::from(canvas_w), i64::from(canvas_h));
    let mut img = RgbaImage::new(canvas_w, canvas_h);
    let (text, hi) = (colors.text(), colors.highlight());
    let wa = view.wordart;
    let lines = leaf_lines(view.text, canvas_w);
    let page = leaf_page_lines(canvas_h, view.line_gap, view.leaf_line_gap);
    let scroll = view.scroll.min(lines.len().saturating_sub(page));
    let spacing = CH + i64::from(view.leaf_line_gap.max(0));
    let mut y = PADDING_Y;
    for line in lines.iter().skip(scroll).take(page) {
        draw_text(&mut img, line, TEXT_INSET, y, fill(view.gradient, text, colors), wa, colors);
        y += spacing;
    }
    let back_y = h - LEAF_RESERVED_BOTTOM - PADDING_Y - CH;
    let top = if view.selected { hi } else { text };
    let total = lines.len();
    let label = if total > page {
        if scroll + page >= total {
            "BACK (END)".to_string()
        } else {
            format!("BACK --More--({}%)", (((scroll + page) * 100) / total).min(100))
        }
    } else {
        "BACK".to_string()
    };
    draw_text(&mut img, &label, TEXT_INSET, back_y, fill(view.gradient, top, colors), wa, colors);
    if view.selected {
        draw_text(&mut img, ">", PADDING_X, back_y, fill(view.gradient, top, colors), wa, colors);
        draw_text(&mut img, "<", w - PADDING_X - ADV, back_y, fill(view.gradient, top, colors), wa, colors);
    }
    img
}

// ---------------------------------------------------------------------------------------------
// Menu system
// ---------------------------------------------------------------------------------------------

/// What a confirm/select did. Only [`MenuAction::Quit`] and [`MenuAction::Selected`] need the
/// app to do something; the rest report navigation the menu already performed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum MenuAction {
    /// A quit/exit item: the app should close.
    Quit,
    /// RESUME/BACK at the top level: the menu hid itself.
    Closed,
    /// RESUME/BACK in a submenu or article: went up one level.
    Back,
    /// Entered the submenu of this label.
    EnteredSubmenu(String),
    /// Opened the text article of this label.
    OpenedText(String),
    /// Cycled an option item to a new value.
    OptionChanged { label: String, value: String },
    /// Any other item. No built-in effect (Python's `on_menu_select` callback, unwired there).
    Selected { label: String, index: usize },
}

/// Result of [`MenuSystem::update`].
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct MenuTick {
    /// The texture must be re-rendered (and the menu is visible, or just hid).
    pub redraw: bool,
    /// An action performed by autoplay, if any.
    pub action: Option<MenuAction>,
}

/// Appearance settings (`MenuState` layout/blink/effects fields).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct MenuStyle {
    /// Blink cycle length in ticks (default 30; at least 1).
    pub blink_period: u32,
    pub blink_enabled: bool,
    pub blink_mode: BlinkMode,
    /// Gap between items in pixels (default 8).
    pub line_gap: i32,
    /// Extra spacing between article lines (default 2).
    pub leaf_line_gap: i32,
    /// Palette-gradient text instead of solid colours.
    pub gradient_enabled: bool,
    /// Glow/shadow/extrude settings, effective only while WordArt is enabled.
    pub wordart: WordArt,
    /// Show `LABEL < VALUE >` for option items.
    pub inline_options: bool,
}

impl Default for MenuStyle {
    fn default() -> Self {
        Self {
            blink_period: 30,
            blink_enabled: true,
            blink_mode: BlinkMode::Invert,
            line_gap: 8,
            leaf_line_gap: 2,
            gradient_enabled: false,
            wordart: WordArt::default(),
            inline_options: true,
        }
    }
}

#[derive(Debug, Clone)]
struct Level {
    items: Vec<String>,
    selected: usize,
}

#[derive(Debug, Clone)]
struct TextLeaf {
    text: String,
    scroll: usize,
}

const QUIT_WORDS: [&str; 4] = ["quit", "exit", "вийти", "вихід"];
const BACK_WORDS: [&str; 4] = ["resume", "back", "назад", "продовжити"];

fn has_word(label: &str, words: &[&str]) -> bool {
    let l = label.to_lowercase();
    words.iter().any(|w| l.contains(w))
}

/// True if selecting `label` quits the app.
pub fn is_quit_label(label: &str) -> bool {
    has_word(label, &QUIT_WORDS)
}

/// True if selecting `label` goes back (or hides the menu at the top level).
pub fn is_back_label(label: &str) -> bool {
    has_word(label, &BACK_WORDS)
}

/// The overlay menu state machine (`MenuManagerModule` + `MenuState`).
#[derive(Debug, Clone)]
pub struct MenuSystem {
    sets: Vec<MenuSet>,
    set_index: usize,
    items: Vec<String>,
    selected: usize,
    visible: bool,
    stack: Vec<Level>,
    leaf: Option<TextLeaf>,
    submenus: HashMap<String, Submenu>,
    option_values: HashMap<String, Vec<String>>,
    option_indices: HashMap<String, usize>,
    canvas: (u32, u32),
    style: MenuStyle,
    wordart_enabled: bool,
    header: HeaderConfig,
    header_lines: Vec<String>,
    calendar_enabled: bool,
    calendar_compact: bool,
    blink_timer: u32,
    autoplay: bool,
    autoplay_with_recording: bool,
    autoplay_timer: u32,
    autoplay_delay_base: u32,
    autoplay_delay_variance: u32,
    tick_accum: f64,
    dirty: bool,
}

impl Default for MenuSystem {
    /// The bundled sets with "Default Menu" active, hidden, on a 256×192 canvas.
    fn default() -> Self {
        Self::new(MenuSet::bundled())
    }
}

impl MenuSystem {
    /// A hidden menu over `sets` (sets without items are dropped) with set 0 active. With no sets
    /// it shows the built-in default items. The canvas starts at 256×192; call
    /// [`set_canvas_size`](Self::set_canvas_size).
    pub fn new(sets: Vec<MenuSet>) -> Self {
        let mut m = Self {
            sets: sets.into_iter().filter(|s| !s.items.is_empty()).collect(),
            set_index: 0,
            items: ["RESUME", "LOAD GAME", "SAVE GAME", "OPTIONS", "QUIT TO DESKTOP"].map(String::from).to_vec(),
            selected: 0,
            visible: false,
            stack: Vec::new(),
            leaf: None,
            submenus: HashMap::new(),
            option_values: HashMap::new(),
            option_indices: HashMap::new(),
            canvas: (256, 192),
            style: MenuStyle::default(),
            wordart_enabled: false,
            header: HeaderConfig::default(),
            header_lines: Vec::new(),
            calendar_enabled: false,
            calendar_compact: true,
            blink_timer: 0,
            autoplay: false,
            autoplay_with_recording: false,
            autoplay_timer: 0,
            autoplay_delay_base: 60,
            autoplay_delay_variance: 30,
            tick_accum: 0.0,
            dirty: true,
        };
        m.select_set(0);
        m
    }

    // ---- sets ------------------------------------------------------------------------------

    pub fn sets(&self) -> &[MenuSet] {
        &self.sets
    }

    /// Index of the active set.
    pub fn set_index(&self) -> usize {
        self.set_index
    }

    /// Replaces all sets (for example after "Load From File") and activates set 0. Ignored if
    /// `sets` has no usable set; returns whether it was applied.
    pub fn replace_sets(&mut self, sets: Vec<MenuSet>) -> bool {
        let sets: Vec<MenuSet> = sets.into_iter().filter(|s| !s.items.is_empty()).collect();
        if sets.is_empty() {
            return false;
        }
        self.sets = sets;
        self.select_set(0)
    }

    /// Activates set `index`: loads its items, submenus and options (all option values back to
    /// the first), cursor to 0, back to the top level. Visibility is unchanged.
    pub fn select_set(&mut self, index: usize) -> bool {
        let Some(set) = self.sets.get(index) else { return false };
        self.set_index = index;
        self.items = set.items.clone();
        self.submenus = set.submenus.clone();
        self.option_values = set.options.clone();
        self.option_indices = set.options.keys().map(|k| (k.clone(), 0)).collect();
        self.selected = 0;
        self.stack.clear();
        self.leaf = None;
        self.dirty = true;
        true
    }

    /// Activates the set whose `filename` (minus a `.json` suffix) equals `name`.
    pub fn select_set_by_name(&mut self, name: &str) -> bool {
        match self.sets.iter().position(|s| s.filename.trim_end_matches(".json") == name) {
            Some(i) => self.select_set(i),
            None => false,
        }
    }

    // ---- state -----------------------------------------------------------------------------

    /// The items of the current level (`["BACK"]` inside an article).
    pub fn items(&self) -> &[String] {
        &self.items
    }

    /// Cursor index into [`items`](Self::items).
    pub fn selected(&self) -> usize {
        self.selected
    }

    /// Label under the cursor.
    pub fn selected_label(&self) -> Option<&str> {
        self.items.get(self.selected).map(String::as_str)
    }

    /// Nesting depth (0 = top level).
    pub fn depth(&self) -> usize {
        self.stack.len()
    }

    pub fn can_go_back(&self) -> bool {
        !self.stack.is_empty()
    }

    /// True while a text article is open.
    pub fn in_text(&self) -> bool {
        self.leaf.is_some()
    }

    /// First visible line of the open article.
    pub fn text_scroll(&self) -> Option<usize> {
        self.leaf.as_ref().map(|l| l.scroll)
    }

    /// Current value of an option item.
    pub fn option_value(&self, label: &str) -> Option<&str> {
        let values = self.option_values.get(label)?;
        values.get(*self.option_indices.get(label).unwrap_or(&0)).map(String::as_str)
    }

    /// Item labels as drawn: option items get ` < VALUE >` when inline options are on.
    pub fn display_items(&self) -> Vec<String> {
        self.items
            .iter()
            .map(|item| match self.option_value(item) {
                Some(v) if self.style.inline_options => format!("{item} < {v} >"),
                _ => item.clone(),
            })
            .collect()
    }

    // ---- visibility ------------------------------------------------------------------------

    pub fn is_visible(&self) -> bool {
        self.visible
    }

    pub fn set_visible(&mut self, visible: bool) {
        if self.visible != visible {
            self.visible = visible;
            self.dirty = true;
        }
    }

    pub fn show(&mut self) {
        self.set_visible(true);
    }

    pub fn hide(&mut self) {
        self.set_visible(false);
    }

    pub fn toggle(&mut self) {
        self.set_visible(!self.visible);
    }

    // ---- navigation ------------------------------------------------------------------------

    /// PageUp: cursor up (wrapping), or one page up inside an article.
    pub fn navigate_up(&mut self) {
        if self.leaf.is_some() {
            self.scroll_text(false);
        } else if !self.items.is_empty() {
            self.selected = (self.selected + self.items.len() - 1) % self.items.len();
            self.dirty = true;
        }
    }

    /// PageDown: cursor down (wrapping), or one page down inside an article (stops at the end).
    pub fn navigate_down(&mut self) {
        if self.leaf.is_some() {
            self.scroll_text(true);
        } else if !self.items.is_empty() {
            self.selected = (self.selected + 1) % self.items.len();
            self.dirty = true;
        }
    }

    fn scroll_text(&mut self, down: bool) {
        let (w, h) = self.canvas;
        let page = leaf_page_lines(h, self.style.line_gap, self.style.leaf_line_gap);
        let Some(leaf) = self.leaf.as_mut() else { return };
        let max_scroll = leaf_lines(&leaf.text, w).len().saturating_sub(page);
        let next =
            if down { (leaf.scroll + page).min(max_scroll) } else { leaf.scroll.min(max_scroll).saturating_sub(page) };
        if next != leaf.scroll {
            leaf.scroll = next;
            self.dirty = true;
        }
    }

    /// Enter key: cycles an option item, otherwise [`select`](Self::select)s the item.
    pub fn confirm(&mut self) -> Option<MenuAction> {
        if self.leaf.is_none() {
            if let Some(action) = self.cycle_option(1) {
                return Some(action);
            }
        }
        self.select()
    }

    /// Activates the item under the cursor (Python `select_item`, the panel Confirm button);
    /// see the module docs for the rules. `None` when there are no items.
    pub fn select(&mut self) -> Option<MenuAction> {
        let label = self.items.get(self.selected)?.clone();
        if self.leaf.is_some() {
            self.go_back();
            return Some(MenuAction::Back);
        }
        match self.submenus.get(&label).cloned() {
            Some(Submenu::Items(items)) => {
                self.push_level(items);
                return Some(MenuAction::EnteredSubmenu(label));
            }
            Some(Submenu::Text(text)) => {
                self.push_level(vec!["BACK".to_string()]);
                self.leaf = Some(TextLeaf { text, scroll: 0 });
                return Some(MenuAction::OpenedText(label));
            }
            None => {}
        }
        if is_quit_label(&label) {
            Some(MenuAction::Quit)
        } else if is_back_label(&label) {
            if self.go_back() {
                Some(MenuAction::Back)
            } else {
                self.hide();
                Some(MenuAction::Closed)
            }
        } else {
            Some(MenuAction::Selected { label, index: self.selected })
        }
    }

    fn push_level(&mut self, items: Vec<String>) {
        let parent = std::mem::replace(&mut self.items, items);
        self.stack.push(Level { items: parent, selected: self.selected });
        self.selected = 0;
        self.dirty = true;
    }

    /// Up one level, restoring the parent's cursor (closes an open article). False at the top.
    pub fn go_back(&mut self) -> bool {
        let Some(level) = self.stack.pop() else { return false };
        self.items = level.items;
        self.selected = level.selected.min(self.items.len().saturating_sub(1));
        self.leaf = None;
        self.dirty = true;
        true
    }

    /// Moves the selected option item's value by `delta` (wrapping). `None` if the item has no
    /// option values (Python `option_left` / `option_right`, which nothing bound).
    pub fn cycle_option(&mut self, delta: i64) -> Option<MenuAction> {
        let label = self.items.get(self.selected)?.clone();
        let values = self.option_values.get(&label).filter(|v| !v.is_empty())?;
        let n = values.len() as i64;
        let idx = self.option_indices.entry(label.clone()).or_insert(0);
        *idx = (*idx as i64 + delta).rem_euclid(n) as usize;
        let value = values[*idx].clone();
        self.dirty = true;
        Some(MenuAction::OptionChanged { label, value })
    }

    // ---- appearance ------------------------------------------------------------------------

    /// Canvas (pixel framebuffer) size in pixels; the texture is drawn 1:1 over it.
    pub fn canvas_size(&self) -> (u32, u32) {
        self.canvas
    }

    pub fn set_canvas_size(&mut self, width: u32, height: u32) {
        if self.canvas != (width, height) {
            self.canvas = (width, height);
            self.dirty = true;
        }
    }

    pub fn style(&self) -> &MenuStyle {
        &self.style
    }

    pub fn set_style(&mut self, mut style: MenuStyle) {
        style.blink_period = style.blink_period.max(1);
        if self.style != style {
            self.style = style;
            self.blink_timer %= self.style.blink_period;
            self.dirty = true;
        }
    }

    /// Blink phase: 1 during the first half of the period, 0 otherwise; always 0 when blinking is
    /// disabled or the mode is [`BlinkMode::Off`].
    pub fn blink_phase(&self) -> u8 {
        let on = self.style.blink_enabled
            && self.style.blink_mode != BlinkMode::Off
            && self.blink_timer < self.style.blink_period / 2;
        u8::from(on)
    }

    /// The "Enable WordArt" switch: gates the glow/shadow/extrude layers and the ASCII header.
    pub fn wordart_enabled(&self) -> bool {
        self.wordart_enabled
    }

    /// Turning WordArt on shuffles a new header (plus the calendar, if enabled and `today` is
    /// given); turning it off clears the header.
    pub fn set_wordart_enabled(&mut self, enabled: bool, today: Option<CivilDate>, rng: &mut Rng) {
        self.wordart_enabled = enabled;
        if enabled {
            self.refresh_header(true, today, rng);
        } else {
            self.header_lines.clear();
        }
        self.dirty = true;
    }

    pub fn header_config(&self) -> &HeaderConfig {
        &self.header
    }

    /// Changes the header source/text/fonts. Call [`refresh_header`](Self::refresh_header) to
    /// regenerate the lines (Python regenerates on source, text and font changes).
    pub fn set_header_config(&mut self, cfg: HeaderConfig) {
        self.header = cfg;
    }

    /// Header lines drawn above the items (empty by default).
    pub fn header_lines(&self) -> &[String] {
        &self.header_lines
    }

    pub fn set_header_lines(&mut self, lines: Vec<String>) {
        self.header_lines = lines;
        self.dirty = true;
    }

    /// Regenerates the header from the config; appends two blank lines and the month calendar
    /// when the calendar is enabled and `today` is given.
    pub fn refresh_header(&mut self, shuffle: bool, today: Option<CivilDate>, rng: &mut Rng) {
        let mut lines = generate_header(&mut self.header, shuffle, rng);
        if let (true, Some(date)) = (self.calendar_enabled, today) {
            let cal = calendar_lines(date, self.calendar_compact);
            if !cal.is_empty() {
                lines.extend([String::new(), String::new()]);
                lines.extend(cal);
            }
        }
        self.header_lines = lines;
        self.dirty = true;
    }

    pub fn calendar_enabled(&self) -> bool {
        self.calendar_enabled
    }

    /// Sets the calendar flag; it shows up at the next header refresh.
    pub fn set_calendar_enabled(&mut self, enabled: bool) {
        self.calendar_enabled = enabled;
    }

    /// Compact (3-column, default) or full calendar style.
    pub fn set_calendar_compact(&mut self, compact: bool) {
        self.calendar_compact = compact;
    }

    // ---- autoplay --------------------------------------------------------------------------

    pub fn autoplay(&self) -> bool {
        self.autoplay
    }

    /// The "Auto-play + Record" flag (the app starts recording if it wants to).
    pub fn autoplay_with_recording(&self) -> bool {
        self.autoplay_with_recording
    }

    /// Starts or stops random navigation (a demo/screensaver mode, active while visible).
    pub fn set_autoplay(&mut self, enabled: bool, with_recording: bool) {
        self.autoplay = enabled;
        self.autoplay_with_recording = enabled && with_recording;
        self.autoplay_timer = 0;
    }

    /// The Navigation Speed slider: base delay `ticks`, variance `max(10, ticks / 2)`.
    pub fn set_autoplay_speed(&mut self, ticks: u32) {
        self.autoplay_delay_base = ticks;
        self.autoplay_delay_variance = (ticks / 2).max(10);
    }

    fn autoplay_step(&mut self, rng: &mut Rng) -> Option<MenuAction> {
        self.autoplay_timer += 1;
        let delay = self.autoplay_delay_base + rng.below(self.autoplay_delay_variance as usize + 1) as u32;
        if self.autoplay_timer < delay {
            return None;
        }
        self.autoplay_timer = 0;
        match rng.below(4) {
            0 => {
                self.navigate_up();
                None
            }
            1 => {
                self.navigate_down();
                None
            }
            2 if self.leaf.is_some() || !self.selected_label().is_some_and(is_quit_label) => self.select(),
            3 if self.go_back() => Some(MenuAction::Back),
            _ => None,
        }
    }

    // ---- time ------------------------------------------------------------------------------

    /// One frame step (Python `update()`): advances the blink timer and, while visible, autoplay.
    pub fn tick(&mut self, rng: &mut Rng) -> Option<MenuAction> {
        let phase = self.blink_phase();
        if self.style.blink_enabled {
            self.blink_timer = (self.blink_timer + 1) % self.style.blink_period.max(1);
        }
        if self.visible && self.blink_phase() != phase {
            self.dirty = true;
        }
        if self.autoplay && self.visible {
            self.autoplay_step(rng)
        } else {
            None
        }
    }

    /// Advances by `dt_seconds` (60 ticks per second, like the quote deck). `redraw` is true when
    /// anything visible changed since the last update that reported it. If several autoplay
    /// actions happen in one call, the last is reported.
    pub fn update(&mut self, dt_seconds: f64, rng: &mut Rng) -> MenuTick {
        let mut action = None;
        if dt_seconds.is_finite() && dt_seconds > 0.0 {
            self.tick_accum += dt_seconds * TICKS_PER_SECOND;
            let mut n = 0;
            while self.tick_accum >= 1.0 && n < MAX_TICKS_PER_UPDATE {
                if let Some(a) = self.tick(rng) {
                    action = Some(a);
                }
                self.tick_accum -= 1.0;
                n += 1;
            }
            if n == MAX_TICKS_PER_UPDATE {
                self.tick_accum = self.tick_accum.min(1.0);
            }
        }
        MenuTick { redraw: std::mem::take(&mut self.dirty), action }
    }

    pub fn needs_redraw(&self) -> bool {
        self.dirty
    }

    /// Forces a redraw report on the next update (for example after a palette change).
    pub fn mark_dirty(&mut self) {
        self.dirty = true;
    }

    // ---- rendering -------------------------------------------------------------------------

    fn effective_wordart(&self) -> WordArt {
        if self.wordart_enabled {
            self.style.wordart
        } else {
            self.style.wordart.disabled()
        }
    }

    /// The canvas-sized menu texture, or `None` while hidden.
    pub fn render(&self, colors: &OverlayColors) -> Option<RgbaImage> {
        if !self.visible {
            return None;
        }
        let (w, h) = self.canvas;
        let wordart = self.effective_wordart();
        if let Some(leaf) = &self.leaf {
            let view = TextLeafView {
                text: &leaf.text,
                scroll: leaf.scroll,
                selected: self.selected == 0,
                line_gap: self.style.line_gap,
                leaf_line_gap: self.style.leaf_line_gap,
                gradient: self.style.gradient_enabled,
                wordart: &wordart,
            };
            return Some(render_text_leaf(&view, w, h, colors));
        }
        let items = self.display_items();
        let view = MenuItemsView {
            items: &items,
            selected: self.selected,
            blink_on: self.blink_phase() == 1,
            blink_mode: self.style.blink_mode,
            line_gap: self.style.line_gap,
            gradient: self.style.gradient_enabled,
            header: &self.header_lines,
            wordart: &wordart,
        };
        Some(render_menu_items(&view, w, h, colors))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn colors() -> OverlayColors {
        OverlayColors::from_u8((0..16).map(|i| [i as u8 * 16, 0, 0]).collect())
    }

    #[test]
    fn bundled_sets() {
        let sets = MenuSet::bundled();
        assert_eq!(sets.len(), 2);
        assert_eq!(sets[1].submenus["OPTIONS"], Submenu::Items(vec!["GRAPHICS".into(), "AUDIO".into(), "BACK".into()]));
        let files = MenuSet::bundled_file_sets();
        assert_eq!(files.len(), 6);
        assert_eq!(files[1].options["КОЛІР ЧОРНИЛ"], ["СИНІЙ", "ЧОРНИЙ", "ЧЕРВОНИЙ"]);
        assert!(matches!(files[5].submenus["МІЖНАРОДНИЙ ДЕНЬ ШУЛЬГ"], Submenu::Text(_)));
    }

    #[test]
    fn parse_formats() {
        let list = MenuSet::parse_json(r#"["A", " ", "B"]"#).unwrap();
        assert_eq!(list[0].items, ["A", "B"]);
        assert_eq!(list[0].name, "Unnamed Menu");
        let wrapped =
            MenuSet::parse_json(r#"{"sets":[{"name":"X","items":["1",2]},{"name":"E","items":[]}]}"#).unwrap();
        assert_eq!(wrapped.len(), 1);
        assert_eq!(wrapped[0].items, ["1", "2"]);
        assert_eq!(wrapped[0].filename, "X");
    }

    #[test]
    fn navigation_wraps() {
        let mut m = MenuSystem::default();
        m.navigate_up();
        assert_eq!(m.selected_label(), Some("QUIT TO DESKTOP"));
        m.navigate_down();
        m.navigate_down();
        assert_eq!(m.selected(), 1);
    }

    #[test]
    fn confirm_actions_default_menu() {
        let mut m = MenuSystem::default();
        m.show();
        m.navigate_up();
        assert_eq!(m.confirm(), Some(MenuAction::Quit));
        assert!(m.is_visible());
        m.navigate_down(); // RESUME
        assert_eq!(m.confirm(), Some(MenuAction::Closed));
        assert!(!m.is_visible());
        m.navigate_down();
        assert_eq!(m.confirm(), Some(MenuAction::Selected { label: "LOAD GAME".into(), index: 1 }));
    }

    #[test]
    fn submenu_and_back_restore_cursor() {
        let mut m = MenuSystem::default();
        assert!(m.select_set_by_name("Demo Minimal Menu"));
        m.show();
        m.navigate_down(); // OPTIONS
        assert_eq!(m.confirm(), Some(MenuAction::EnteredSubmenu("OPTIONS".into())));
        assert_eq!((m.items().len(), m.selected(), m.depth()), (3, 0, 1));
        m.navigate_up(); // BACK
        assert_eq!(m.confirm(), Some(MenuAction::Back));
        assert_eq!((m.selected_label(), m.depth()), (Some("OPTIONS"), 0));
        m.navigate_down(); // BACK at root hides
        assert_eq!(m.confirm(), Some(MenuAction::Closed));
        assert!(!m.is_visible());
    }

    #[test]
    fn options_cycle_and_render_inline() {
        let mut m = MenuSystem::new(MenuSet::bundled_file_sets());
        m.select_set(1);
        m.navigate_up(); // ВИЙТИ НА ОБІД
        assert_eq!(m.confirm(), Some(MenuAction::Quit));
        m.navigate_up(); // НАЛАШТУВАННЯ ПЕЧАТОК
        assert_eq!(m.confirm(), Some(MenuAction::EnteredSubmenu("НАЛАШТУВАННЯ ПЕЧАТОК".into())));
        m.navigate_down(); // КОЛІР ЧОРНИЛ
        assert_eq!(m.option_value("КОЛІР ЧОРНИЛ"), Some("СИНІЙ"));
        assert_eq!(
            m.confirm(),
            Some(MenuAction::OptionChanged { label: "КОЛІР ЧОРНИЛ".into(), value: "ЧОРНИЙ".into() })
        );
        assert_eq!(m.display_items()[1], "КОЛІР ЧОРНИЛ < ЧОРНИЙ >");
        m.cycle_option(-2);
        assert_eq!(m.option_value("КОЛІР ЧОРНИЛ"), Some("ЧЕРВОНИЙ"));
        m.navigate_up();
        m.navigate_up(); // НАЗАД
        assert_eq!(m.confirm(), Some(MenuAction::Back));
        assert_eq!(m.depth(), 0);
    }

    #[test]
    fn text_article_pages() {
        let mut m = MenuSystem::new(MenuSet::bundled_file_sets());
        m.select_set(5);
        m.set_canvas_size(256, 192);
        m.show();
        m.navigate_down();
        m.navigate_down(); // МІЖНАРОДНИЙ ДЕНЬ ШУЛЬГ
        assert_eq!(m.confirm(), Some(MenuAction::OpenedText("МІЖНАРОДНИЙ ДЕНЬ ШУЛЬГ".into())));
        assert!(m.in_text());
        assert_eq!(m.items(), ["BACK"]);
        let page = leaf_page_lines(192, 8, 2);
        assert_eq!(page, 15); // (192 - 6 - 15 - 30 - 6) / 9
        m.navigate_down();
        assert_eq!(m.text_scroll(), Some(page));
        for _ in 0..100 {
            m.navigate_down();
        }
        let total = leaf_lines(
            match &m.sets()[5].submenus["МІЖНАРОДНИЙ ДЕНЬ ШУЛЬГ"] {
                Submenu::Text(t) => t,
                _ => unreachable!(),
            },
            256,
        )
        .len();
        assert_eq!(m.text_scroll(), Some(total - page));
        m.navigate_up();
        assert_eq!(m.text_scroll(), Some(total - 2 * page));
        assert!(m.render(&colors()).is_some());
        assert_eq!(m.confirm(), Some(MenuAction::Back));
        assert!(!m.in_text());
        assert_eq!(m.selected(), 2);
    }

    #[test]
    fn blink_phase_follows_timer() {
        let mut rng = Rng::new(3);
        let mut m = MenuSystem::default();
        m.show();
        assert!(m.update(0.0, &mut rng).redraw);
        assert_eq!(m.blink_phase(), 1);
        for _ in 0..14 {
            m.tick(&mut rng);
        }
        assert_eq!(m.blink_phase(), 1);
        assert!(!m.needs_redraw());
        m.tick(&mut rng); // timer 15 = period / 2
        assert_eq!(m.blink_phase(), 0);
        assert!(m.needs_redraw());
        for _ in 0..15 {
            m.tick(&mut rng);
        }
        assert_eq!(m.blink_phase(), 1);
        m.set_style(MenuStyle { blink_mode: BlinkMode::Off, ..MenuStyle::default() });
        assert_eq!(m.blink_phase(), 0);
    }

    #[test]
    fn autoplay_navigates_but_never_quits() {
        let mut rng = Rng::new(9);
        let mut m = MenuSystem::default();
        m.set_autoplay(true, false);
        m.show();
        let mut moved = false;
        for _ in 0..20_000 {
            if !m.is_visible() {
                m.show();
            }
            let before = m.selected();
            let action = m.tick(&mut rng);
            assert_ne!(action, Some(MenuAction::Quit));
            moved |= m.selected() != before;
        }
        assert!(moved);
        m.hide();
        assert_eq!(m.tick(&mut rng), None);
    }

    #[test]
    fn hidden_menu_renders_nothing() {
        let m = MenuSystem::default();
        assert!(m.render(&colors()).is_none());
    }

    #[test]
    fn box_width_has_no_float_gap() {
        assert_eq!(menu_box_width(192), 200);
        assert_eq!(menu_box_width(256), 200);
        assert_eq!(menu_box_width(320), 224);
        assert_eq!(menu_box_width(857), 599);
        assert_eq!(menu_box_width(1000), 600);
        // 320x240 draws (Python drew nothing at this width).
        let mut m = MenuSystem::default();
        m.set_canvas_size(320, 240);
        m.show();
        let img = m.render(&colors()).unwrap();
        assert!(img.data.chunks(4).any(|p| p[3] == 255));
    }

    #[test]
    fn wordart_gated_by_master_switch() {
        let mut rng = Rng::new(1);
        let mut m = MenuSystem::default();
        m.show();
        let plain = m.render(&colors()).unwrap();
        let style =
            MenuStyle { wordart: WordArt { shadow_enabled: true, ..WordArt::default() }, ..MenuStyle::default() };
        m.set_style(style);
        assert_eq!(m.render(&colors()).unwrap(), plain);
        m.set_wordart_enabled(true, None, &mut rng);
        m.set_header_lines(Vec::new());
        assert_ne!(m.render(&colors()).unwrap(), plain);
    }

    #[test]
    fn header_and_calendar() {
        let mut rng = Rng::new(1);
        let mut m = MenuSystem::default();
        m.set_calendar_enabled(true);
        m.refresh_header(false, Some(CivilDate { year: 2026, month: 11, day: 2 }), &mut rng);
        let lines = m.header_lines();
        assert_eq!(lines[lines.len() - 10..lines.len() - 8], ["", ""]); // then 8 calendar lines
        assert_eq!(lines.last().map(String::as_str), Some("30"));
        m.set_wordart_enabled(false, None, &mut rng);
        assert!(m.header_lines().is_empty());
    }
}
