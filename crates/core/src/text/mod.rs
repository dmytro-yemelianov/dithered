//! Text overlays: the 5x7 bitmap font, the quote strip and the retro overlay menu (port of
//! `utils/font.py`, `modules/manager_quote.py`, `modules/manager_menu.py` and the quote/menu set
//! modules).
//!
//! Everything here is pure: the overlays render into [`RgbaImage`](crate::RgbaImage)s (RGBA8,
//! row 0 = top) that the renderer uploads with NEAREST filtering and draws into the pixel
//! framebuffer after the dither pass, quote first and menu on top. Overlay alpha is binary: the
//! overlay shader treats any alpha > 0 as opaque, and every pixel written here is either fully
//! transparent or alpha 255.
//!
//! - [`font`]: glyph lookup and [`font::draw_text`] (shadow → extrude → glow → foreground layers).
//! - [`quotes`]: [`render_quote_strip`] (the `width × 24` strip) and [`QuoteDeck`] (sets,
//!   300-tick rotation, dwell-and-scroll for long quotes).
//! - [`menu`]: [`MenuSystem`] (sets, submenus, option values, text articles, autoplay) returning
//!   [`MenuAction`]s, and [`render_menu_items`] / [`render_text_leaf`] (the canvas-sized menu
//!   texture).
//! - [`ascii`]: menu header banners and the calendar.
//! - [`colors`]: [`OverlayColors`], the 8-bit palette view the overlays draw with.
//! - [`wrap`]: a port of Python's `textwrap.wrap` used for menu labels and articles.
//!
//! Typical frame:
//! ```
//! use dither_core::palettes::Selection;
//! use dither_core::rng::Rng;
//! use dither_core::text::{MenuSystem, OverlayColors, QuoteDeck};
//!
//! let mut rng = Rng::new(1);
//! let mut quotes = QuoteDeck::default();
//! let mut menu = MenuSystem::default();
//! quotes.set_width(256);
//! menu.set_canvas_size(256, 192);
//! let colors = OverlayColors::from_selection(&Selection::default(), &[]);
//!
//! if quotes.update(1.0 / 60.0, &mut rng) {
//!     let strip = quotes.render_strip(&colors); // upload, or hide the quad on None
//!     assert_eq!(strip.unwrap().height, 24);
//! }
//! let tick = menu.update(1.0 / 60.0, &mut rng);
//! if tick.redraw {
//!     let _texture = menu.render(&colors); // None while hidden
//! }
//! ```
//!
//! # Differences from the Python version
//! Each submodule lists its own under the same heading. In short:
//! - menu box width is an integer, so the menu also draws at canvas widths 286–857 ([`menu`]);
//! - quote changes always restart the scroll; timing is 60 ticks per second of `dt` ([`quotes`]);
//! - inline option values, text articles, Ukrainian back/quit keywords and the `assets/asciiart`
//!   header banners work ([`menu`], [`ascii`]);
//! - the WordArt switch gates menu effects; menu autoplay never quits the app ([`menu`]);
//! - the palette is passed at render time, so same-mode palette changes re-colour the overlays;
//! - inert Python code (border patterns, background contrast, `applied_active`, gradient
//!   variability) is not ported ([`font`], [`menu`], [`quotes`]).

pub mod ascii;
pub mod colors;
pub mod font;
pub mod menu;
pub mod quotes;
pub mod wrap;

pub use ascii::{CivilDate, HeaderConfig, HeaderSource};
pub use colors::OverlayColors;
pub use font::{draw_text, Fill, WordArt};
pub use menu::{
    render_menu_items, render_text_leaf, BlinkMode, MenuAction, MenuItemsView, MenuSet, MenuStyle, MenuSystem,
    MenuTick, Submenu, TextLeafView,
};
pub use quotes::{render_quote_strip, QuoteDeck, QuoteOrder, QuoteSet, QuoteStyle, ScrollPhase, STRIP_HEIGHT};
