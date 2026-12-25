//! Quote strip texture and quote rotation (port of `utils/font.py::create_text_texture` and
//! `modules/manager_quote.py`, with the quote sets of `quotes_en`, `quotes_ua` and
//! `quotes_from_assets`).
//!
//! # The strip
//! [`render_quote_strip`] builds a `width × 24` RGBA image that the renderer draws over the
//! bottom 24 rows of the canvas, 1:1 and binary-opaque (any alpha > 0 is opaque):
//! - an opaque box `[8, W-8) × [4, 19)` in palette colour 0, transparent elsewhere;
//! - the quote as one line, left-aligned at (12, 8), palette-index gradient 15 → 8 by default;
//! - if the text is wider than the box minus padding (`chars × 6 > box_w - 8`) it is shifted left
//!   by the scroll offset. Glyphs are **not** clipped to the box and bleed into the side margins.
//!
//! # Rotation
//! [`QuoteDeck`] advances in fixed ticks (Python's per-frame `update()`):
//! - each quote shows for `duration` ticks (300), then the next one (sequential, wrapping);
//! - a quote wider than the strip waits `dwell` ticks (60), scrolls `speed` px per tick (1) until
//!   its last glyph plus 8 px is visible, waits `dwell` ticks again, then moves to the next quote.
//!   That lasts `61 + ceil(max_scroll / speed) + 61` ticks unless the 300-tick timer fires first.
//!
//! # Differences from the Python version
//! - **Timing** runs at a fixed 60 ticks per second of `dt` passed to [`QuoteDeck::update`]
//!   (about 5 s per quote). Python counted `update()` calls, so it ran at the frame rate below
//!   62.5 fps and every second frame above it. [`QuoteDeck::tick`] is the frame-exact step.
//! - **Scroll reset on every quote change.** When the 300-tick timer fired mid-scroll, Python kept
//!   the scroll offset and phase for the next quote; `next`/`previous` did the same. Here any
//!   quote change restarts at offset 0 with the start pause.
//! - The overlay palette is an argument of [`QuoteDeck::render_strip`], so a palette change within
//!   the same palette mode re-colours the strip as soon as the caller re-renders. Python only
//!   rebuilt it on the next quote, scroll step or mode change. Call [`QuoteDeck::mark_dirty`]
//!   when the palette changes to get `true` from the next `update`.
//! - Added [`QuoteOrder::Random`] (Python is sequential only, which stays the default).
//! - Dropped the inert `gradient_variability`, `fit_enabled` and border-pattern hooks.
//! - Duration, enable, scroll speed and dwell have working setters. The matching Python panel
//!   controls had no handler and did nothing.

use serde::{Deserialize, Serialize};

use super::colors::OverlayColors;
use super::font::{draw_text, fill_rect, text_width, Fill, WordArt, ADVANCE, GLYPH_HEIGHT, GLYPH_WIDTH};
use crate::rng::Rng;
use crate::RgbaImage;

/// Height of the quote strip texture in pixels.
pub const STRIP_HEIGHT: u32 = 24;
/// Rotation ticks per second of `dt` (Python's effective update rate at 60 fps).
pub const TICKS_PER_SECOND: f64 = 60.0;
/// At most this many ticks run per [`QuoteDeck::update`] call; the rest of a long stall is dropped.
pub const MAX_TICKS_PER_UPDATE: u32 = 30;

const BOX_PADDING: i64 = 4;
const SCREEN_MARGIN: i64 = 8;

/// Colouring of the quote text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct QuoteStyle {
    /// Palette index of the top glyph row (clamped when drawing).
    pub gradient_top_idx: i32,
    /// Palette index of the bottom glyph row (clamped when drawing).
    pub gradient_bottom_idx: i32,
    pub wordart: WordArt,
}

impl Default for QuoteStyle {
    fn default() -> Self {
        Self { gradient_top_idx: 15, gradient_bottom_idx: 8, wordart: WordArt::default() }
    }
}

/// Renders the `width × 24` quote strip (`create_text_texture`). `scroll_offset` is in pixels.
pub fn render_quote_strip(
    quote: &str,
    width: u32,
    scroll_offset: i32,
    style: &QuoteStyle,
    colors: &OverlayColors,
) -> RgbaImage {
    let w = i64::from(width);
    let mut img = RgbaImage::new(width, STRIP_HEIGHT);

    let box_w = (w - SCREEN_MARGIN * 2).max(0);
    let box_x0 = SCREEN_MARGIN.max((w - box_w).div_euclid(2));
    let box_x1 = (w - SCREEN_MARGIN).min(box_x0 + box_w);
    let box_w = box_x1 - box_x0;
    let box_h = i64::from(GLYPH_HEIGHT) + BOX_PADDING * 2;
    let box_y0 = (i64::from(STRIP_HEIGHT) - box_h).div_euclid(2);
    fill_rect(&mut img, box_x0, box_y0, box_x1, box_y0 + box_h, colors.background());

    let offset = if i64::from(text_width(quote)) > box_w - 2 * BOX_PADDING { -i64::from(scroll_offset) } else { 0 };
    let fill = Fill::Gradient { top: i64::from(style.gradient_top_idx), bottom: i64::from(style.gradient_bottom_idx) };
    draw_text(&mut img, quote, box_x0 + BOX_PADDING + offset, box_y0 + BOX_PADDING, fill, &style.wordart, colors);
    img
}

/// A named list of quotes (`QuoteSet`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QuoteSet {
    #[serde(default = "default_name")]
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default = "default_language")]
    pub language: String,
    #[serde(default)]
    pub author: String,
    #[serde(default = "default_version")]
    pub version: String,
    #[serde(default)]
    pub quotes: Vec<String>,
    /// Identifier used by [`QuoteDeck::select_set_by_name`]; the set name for module sets.
    #[serde(default)]
    pub filename: String,
}

fn default_name() -> String {
    "Unnamed".to_string()
}

fn default_language() -> String {
    "en".to_string()
}

fn default_version() -> String {
    "1.0".to_string()
}

impl QuoteSet {
    /// The 8 sets the Python app registers at startup, in its order: English Default, Ukrainian
    /// Module Set, then the six sets from `assets/quotes.json`.
    pub fn bundled() -> Vec<QuoteSet> {
        Self::parse_json(include_str!("../../data/text/quote_sets.json")).expect("bundled quote_sets.json is valid")
    }

    /// Parses quote sets: a list of set objects (the `assets/quotes.json` format) or one set
    /// object. Sets without quotes are dropped. A missing `filename` becomes the set name.
    pub fn parse_json(json: &str) -> Result<Vec<QuoteSet>, serde_json::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum OneOrMany {
            Many(Vec<QuoteSet>),
            One(QuoteSet),
        }
        let sets = match serde_json::from_str::<OneOrMany>(json.trim_start_matches('\u{feff}'))? {
            OneOrMany::Many(v) => v,
            OneOrMany::One(s) => vec![s],
        };
        Ok(sets
            .into_iter()
            .filter(|s| !s.quotes.is_empty())
            .map(|mut s| {
                if s.filename.is_empty() {
                    s.filename = s.name.clone();
                }
                s
            })
            .collect())
    }
}

/// Phase of the long-quote scroll.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum ScrollPhase {
    /// Waiting before scrolling.
    #[default]
    StartPause,
    /// Moving left.
    Scrolling,
    /// Waiting at the end before the next quote.
    EndPause,
}

/// How the next quote is chosen when a quote's time is up.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum QuoteOrder {
    /// In list order, wrapping (Python's only mode).
    #[default]
    Sequential,
    /// A random quote other than the current one.
    Random,
}

/// Quote sets plus the rotation and scrolling state (`QuoteManagerModule` + `QuoteState`).
///
/// Drive it with [`update`](Self::update) once per frame; when it returns `true`, re-render with
/// [`render_strip`](Self::render_strip) and upload.
#[derive(Debug, Clone)]
pub struct QuoteDeck {
    sets: Vec<QuoteSet>,
    set_index: usize,
    quotes: Vec<String>,
    index: usize,
    timer: u32,
    duration: u32,
    enabled: bool,
    order: QuoteOrder,
    width: u32,
    style: QuoteStyle,
    scroll_enabled: bool,
    scroll_speed: u32,
    scroll_dwell: u32,
    scroll_offset: i32,
    pause_counter: u32,
    phase: ScrollPhase,
    tick_accum: f64,
    dirty: bool,
}

impl Default for QuoteDeck {
    /// The bundled sets with set 0 active, 256 px wide.
    fn default() -> Self {
        Self::new(QuoteSet::bundled())
    }
}

impl QuoteDeck {
    /// A deck over `sets` (sets without quotes are dropped) with set 0 active. With no sets the
    /// quote list is empty and nothing is shown. The strip width starts at 256; call
    /// [`set_width`](Self::set_width) with the canvas width.
    pub fn new(sets: Vec<QuoteSet>) -> Self {
        let mut deck = Self {
            sets: sets.into_iter().filter(|s| !s.quotes.is_empty()).collect(),
            set_index: 0,
            quotes: Vec::new(),
            index: 0,
            timer: 0,
            duration: 300,
            enabled: true,
            order: QuoteOrder::Sequential,
            width: 256,
            style: QuoteStyle::default(),
            scroll_enabled: true,
            scroll_speed: 1,
            scroll_dwell: 60,
            scroll_offset: 0,
            pause_counter: 0,
            phase: ScrollPhase::StartPause,
            tick_accum: 0.0,
            dirty: true,
        };
        deck.select_set(0);
        deck
    }

    // ---- sets and quotes -------------------------------------------------------------------

    /// All quote sets.
    pub fn sets(&self) -> &[QuoteSet] {
        &self.sets
    }

    /// Index of the active set.
    pub fn set_index(&self) -> usize {
        self.set_index
    }

    /// The active set, if any.
    pub fn current_set(&self) -> Option<&QuoteSet> {
        self.sets.get(self.set_index)
    }

    /// Activates set `index`: loads its quotes, resets index, timer and scroll. False if out of range.
    pub fn select_set(&mut self, index: usize) -> bool {
        let Some(set) = self.sets.get(index) else { return false };
        self.quotes = set.quotes.clone();
        self.set_index = index;
        self.index = 0;
        self.timer = 0;
        self.reset_scroll();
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

    /// Replaces the active quote list (Python `set_quotes`), resetting index, timer and scroll.
    pub fn set_quotes(&mut self, quotes: Vec<String>) {
        self.quotes = quotes;
        self.index = 0;
        self.timer = 0;
        self.reset_scroll();
        self.dirty = true;
    }

    /// The active quote list.
    pub fn quotes(&self) -> &[String] {
        &self.quotes
    }

    /// The quote on screen, or `""` when there are none.
    pub fn current_quote(&self) -> &str {
        self.quotes.get(self.index).map_or("", String::as_str)
    }

    /// Index of the current quote in [`quotes`](Self::quotes).
    pub fn index(&self) -> usize {
        self.index
    }

    /// Ticks the current quote has been shown.
    pub fn timer(&self) -> u32 {
        self.timer
    }

    /// Next quote in list order (wrapping); resets the timer and the scroll.
    pub fn next(&mut self) {
        if !self.quotes.is_empty() {
            self.go_to((self.index + 1) % self.quotes.len());
        }
    }

    /// Previous quote in list order (wrapping); resets the timer and the scroll.
    pub fn previous(&mut self) {
        if !self.quotes.is_empty() {
            self.go_to((self.index + self.quotes.len() - 1) % self.quotes.len());
        }
    }

    fn go_to(&mut self, index: usize) {
        self.index = index;
        self.timer = 0;
        self.reset_scroll();
        self.dirty = true;
    }

    fn advance(&mut self, rng: &mut Rng) {
        let n = self.quotes.len();
        if n == 0 {
            return;
        }
        let next = match self.order {
            QuoteOrder::Random if n > 1 => (self.index + 1 + rng.below(n - 1)) % n,
            _ => (self.index + 1) % n,
        };
        self.go_to(next);
    }

    fn reset_scroll(&mut self) {
        if self.scroll_offset != 0 {
            self.dirty = true;
        }
        self.scroll_offset = 0;
        self.pause_counter = 0;
        self.phase = ScrollPhase::StartPause;
    }

    // ---- settings --------------------------------------------------------------------------

    /// Whether the strip is shown and the rotation runs (F2 / View → Show Quotes).
    pub fn is_enabled(&self) -> bool {
        self.enabled
    }

    /// Shows or hides the strip. While disabled the timer and scroll are frozen.
    pub fn set_enabled(&mut self, enabled: bool) {
        if self.enabled != enabled {
            self.enabled = enabled;
            self.dirty = true;
        }
    }

    /// Ticks per quote (default 300).
    pub fn duration(&self) -> u32 {
        self.duration
    }

    /// Sets the ticks per quote; 0 is ignored.
    pub fn set_duration(&mut self, ticks: u32) {
        if ticks > 0 {
            self.duration = ticks;
        }
    }

    pub fn order(&self) -> QuoteOrder {
        self.order
    }

    pub fn set_order(&mut self, order: QuoteOrder) {
        self.order = order;
    }

    /// Strip width in pixels (the canvas width).
    pub fn width(&self) -> u32 {
        self.width
    }

    /// Sets the strip width (Python `set_texture_dimensions(pixel_width, 24)`).
    pub fn set_width(&mut self, width: u32) {
        if self.width != width {
            self.width = width;
            self.dirty = true;
        }
    }

    pub fn style(&self) -> &QuoteStyle {
        &self.style
    }

    /// Sets the gradient and WordArt settings.
    pub fn set_style(&mut self, style: QuoteStyle) {
        if self.style != style {
            self.style = style;
            self.dirty = true;
        }
    }

    pub fn scroll_enabled(&self) -> bool {
        self.scroll_enabled
    }

    /// Enables scrolling of quotes wider than the strip (default on). When off they are cut.
    pub fn set_scroll_enabled(&mut self, enabled: bool) {
        self.scroll_enabled = enabled;
        self.dirty = true;
    }

    /// Scroll speed in pixels per tick (default 1).
    pub fn scroll_speed(&self) -> u32 {
        self.scroll_speed
    }

    pub fn set_scroll_speed(&mut self, px_per_tick: u32) {
        self.scroll_speed = px_per_tick.max(1);
    }

    /// Pause before and after scrolling, in ticks (default 60).
    pub fn scroll_dwell(&self) -> u32 {
        self.scroll_dwell
    }

    pub fn set_scroll_dwell(&mut self, ticks: u32) {
        self.scroll_dwell = ticks;
    }

    /// Current scroll offset in pixels.
    pub fn scroll_offset(&self) -> i32 {
        self.scroll_offset
    }

    pub fn scroll_phase(&self) -> ScrollPhase {
        self.phase
    }

    // ---- time ------------------------------------------------------------------------------

    /// Advances by `dt_seconds` of wall time (60 ticks per second, at most
    /// [`MAX_TICKS_PER_UPDATE`] per call). Returns true when the strip must be re-rendered:
    /// the quote, scroll offset, width, style or visibility changed since the last `true`, or
    /// [`mark_dirty`](Self::mark_dirty) was called.
    pub fn update(&mut self, dt_seconds: f64, rng: &mut Rng) -> bool {
        if dt_seconds.is_finite() && dt_seconds > 0.0 {
            self.tick_accum += dt_seconds * TICKS_PER_SECOND;
            let mut n = 0;
            while self.tick_accum >= 1.0 && n < MAX_TICKS_PER_UPDATE {
                self.tick(rng);
                self.tick_accum -= 1.0;
                n += 1;
            }
            if n == MAX_TICKS_PER_UPDATE {
                self.tick_accum = self.tick_accum.min(1.0);
            }
        }
        std::mem::take(&mut self.dirty)
    }

    /// One rotation step (one Python `update()` call). Does nothing while disabled or empty.
    pub fn tick(&mut self, rng: &mut Rng) {
        if !self.enabled || self.quotes.is_empty() {
            return;
        }
        self.timer += 1;
        if self.timer >= self.duration {
            self.advance(rng);
        }

        let len = self.current_quote().chars().count() as i64;
        let text_w = if len == 0 { 0 } else { (len - 1) * i64::from(ADVANCE) + i64::from(GLYPH_WIDTH) };
        let visible = (i64::from(self.width) - 8).max(0);
        if !(self.scroll_enabled && text_w > visible) {
            self.reset_scroll();
            return;
        }
        let max_scroll = (text_w - visible + i64::from(GLYPH_WIDTH)).max(0);
        match self.phase {
            ScrollPhase::StartPause => {
                if self.pause_counter < self.scroll_dwell {
                    self.pause_counter += 1;
                } else {
                    self.pause_counter = 0;
                    self.phase = ScrollPhase::Scrolling;
                }
            }
            ScrollPhase::Scrolling => {
                let next = (i64::from(self.scroll_offset) + i64::from(self.scroll_speed)).min(max_scroll) as i32;
                if next != self.scroll_offset {
                    self.scroll_offset = next;
                    self.dirty = true;
                }
                if i64::from(self.scroll_offset) >= max_scroll {
                    self.phase = ScrollPhase::EndPause;
                    self.pause_counter = 0;
                }
            }
            ScrollPhase::EndPause => {
                if self.pause_counter < self.scroll_dwell {
                    self.pause_counter += 1;
                } else {
                    self.advance(rng);
                }
            }
        }
    }

    /// True if something changed since the last `update` that returned true.
    pub fn needs_redraw(&self) -> bool {
        self.dirty
    }

    /// Forces the next `update` to return true (for example after a palette change).
    pub fn mark_dirty(&mut self) {
        self.dirty = true;
    }

    /// The strip for the current state, or `None` when disabled or there is no quote.
    pub fn render_strip(&self, colors: &OverlayColors) -> Option<RgbaImage> {
        let quote = self.current_quote();
        (self.enabled && !quote.is_empty())
            .then(|| render_quote_strip(quote, self.width, self.scroll_offset, &self.style, colors))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn deck(quotes: &[&str]) -> QuoteDeck {
        QuoteDeck::new(vec![QuoteSet {
            name: "t".into(),
            description: String::new(),
            language: "en".into(),
            author: String::new(),
            version: "1.0".into(),
            quotes: quotes.iter().map(|s| s.to_string()).collect(),
            filename: "t".into(),
        }])
    }

    #[test]
    fn bundled_sets_match_python_runtime_order() {
        let sets = QuoteSet::bundled();
        let names: Vec<_> = sets.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(
            names,
            [
                "English Default",
                "Ukrainian Module Set",
                "Post-irony UA",
                "Ukrainian",
                "English",
                "Gaming",
                "Gaming Ukrainian",
                "Programming"
            ]
        );
        let counts: Vec<_> = sets.iter().map(|s| s.quotes.len()).collect();
        assert_eq!(counts, [15, 3, 53, 24, 24, 26, 26, 25]);
        let d = QuoteDeck::default();
        assert_eq!(d.current_quote(), "PIXELS TELL STORIES");
    }

    #[test]
    fn short_quote_rotates_every_300_ticks() {
        let mut rng = Rng::new(1);
        let mut d = deck(&["A", "B", "C"]);
        assert!(d.update(0.0, &mut rng)); // initial render
        for _ in 0..299 {
            d.tick(&mut rng);
        }
        assert_eq!((d.index(), d.timer()), (0, 299));
        assert!(!d.needs_redraw());
        d.tick(&mut rng);
        assert_eq!((d.index(), d.timer()), (1, 0));
        assert!(d.needs_redraw());
        for _ in 0..600 {
            d.tick(&mut rng);
        }
        assert_eq!(d.index(), 0); // wrapped
    }

    #[test]
    fn update_converts_seconds_to_ticks() {
        let mut rng = Rng::new(1);
        let mut d = deck(&["A", "B"]);
        for _ in 0..300 {
            d.update(1.0 / 60.0, &mut rng);
        }
        assert_eq!(d.index(), 1);
        // A long stall runs at most MAX_TICKS_PER_UPDATE ticks.
        d.update(100.0, &mut rng);
        assert_eq!(d.timer(), MAX_TICKS_PER_UPDATE);
    }

    #[test]
    fn long_quote_dwells_scrolls_dwells_then_advances() {
        let mut rng = Rng::new(1);
        // 50 chars at width 256: text_w = 49*6+8 = 302, visible = 248, max_scroll = 62.
        let long = "X".repeat(50);
        let mut d = deck(&[&long, "short"]);
        let mut offsets = Vec::new();
        for _ in 0..(61 + 62 + 61) {
            d.tick(&mut rng);
            offsets.push(d.scroll_offset());
        }
        assert_eq!(offsets[60], 0);
        assert_eq!(d.scroll_phase(), ScrollPhase::StartPause);
        assert_eq!(offsets[61], 1);
        assert_eq!(offsets[61 + 61], 62);
        assert_eq!(d.index(), 1, "advanced after the end pause");
        assert_eq!(d.scroll_offset(), 0);
        assert_eq!(d.timer(), 0);
    }

    #[test]
    fn timer_firing_mid_scroll_resets_scroll() {
        let mut rng = Rng::new(1);
        let long = "Y".repeat(100); // max_scroll = 99*6+8-248+8 = 362 > 300 ticks
        let mut d = deck(&[&long, &long]);
        for _ in 0..299 {
            d.tick(&mut rng);
        }
        assert!(d.scroll_offset() > 0);
        d.tick(&mut rng);
        assert_eq!(d.index(), 1);
        assert_eq!(d.scroll_offset(), 0);
        assert_eq!(d.scroll_phase(), ScrollPhase::StartPause);
    }

    #[test]
    fn next_previous_and_sets() {
        let mut d = QuoteDeck::default();
        d.previous();
        assert_eq!(d.index(), 14);
        d.next();
        d.next();
        assert_eq!(d.index(), 1);
        assert!(d.select_set_by_name("Ukrainian Module Set"));
        assert_eq!((d.set_index(), d.index()), (1, 0));
        assert!(!d.select_set(99));
        assert_eq!(d.quotes().len(), 3);
    }

    #[test]
    fn disabled_freezes_and_hides() {
        let mut rng = Rng::new(1);
        let mut d = deck(&["A", "B"]);
        d.set_enabled(false);
        for _ in 0..1000 {
            d.tick(&mut rng);
        }
        assert_eq!((d.index(), d.timer()), (0, 0));
        assert!(d.render_strip(&OverlayColors::new(&[])).is_none());
        d.set_enabled(true);
        assert!(d.update(0.0, &mut rng));
        assert!(d.render_strip(&OverlayColors::new(&[])).is_some());
        assert!(QuoteDeck::new(vec![]).render_strip(&OverlayColors::new(&[])).is_none());
    }

    #[test]
    fn random_order_never_repeats() {
        let mut rng = Rng::new(42);
        let mut d = deck(&["A", "B", "C", "D"]);
        d.set_order(QuoteOrder::Random);
        d.set_duration(1);
        let mut prev = d.index();
        for _ in 0..200 {
            d.tick(&mut rng);
            assert_ne!(d.index(), prev);
            prev = d.index();
        }
    }

    #[test]
    fn strip_box_geometry() {
        let colors = OverlayColors::from_u8((0..16).map(|i| [i as u8 * 10, 0, 0]).collect());
        let img = render_quote_strip("", 64, 0, &QuoteStyle::default(), &colors);
        let alpha = |x: usize, y: usize| img.data[(y * 64 + x) * 4 + 3];
        assert_eq!(
            (alpha(7, 4), alpha(8, 4), alpha(55, 18), alpha(56, 18), alpha(8, 3), alpha(8, 19)),
            (0, 255, 255, 0, 0, 0)
        );
        assert_eq!(render_quote_strip("x", 4, 0, &QuoteStyle::default(), &colors).data.len(), 4 * 24 * 4);
    }

    #[test]
    fn parse_json_formats() {
        let one = QuoteSet::parse_json(r#"{"name":"A","quotes":["q"]}"#).unwrap();
        assert_eq!(QuoteSet::parse_json(r#"[{"quotes":["q"]}]"#).unwrap()[0].name, "Unnamed");
        assert_eq!((one[0].filename.as_str(), one[0].language.as_str()), ("A", "en"));
        let many = QuoteSet::parse_json("\u{feff}[{\"name\":\"A\",\"quotes\":[]},{\"name\":\"B\",\"quotes\":[\"x\"]}]")
            .unwrap();
        assert_eq!(many.len(), 1);
    }
}
