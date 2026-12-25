//! ASCII-art menu header and calendar lines (port of `MenuManagerModule._refresh_ascii_header`,
//! `_load_ascii_from_files`, `_generate_ascii_pyfiglet`, `_generate_ascii_art`, `_generate_calendar`).
//!
//! The header is only drawn by the overlay menu, top-left at y = 0. There is no figlet engine in
//! the core: the renders were baked from the Python run into `data/text/ascii_headers.json`
//! (the 17 banners in `assets/asciiart/` plus the pyfiglet and `art` renders of "PYXEL").
//!
//! # Differences from the Python version
//! - **Files source** reads the baked `assets/asciiart/*.txt` banners. Python globs
//!   `modern_dither/assets/ascii/`, which does not exist, so it always shows the 3-line `=====`
//!   fallback; the original manager and the folder's README use `assets/asciiart/`. Without
//!   shuffle the first banner by name is used (Python used directory order).
//! - **pyfiglet / art sources** only have pre-renders of the text "PYXEL". Any other text gets the
//!   3-line fallback banner with that text, which is what Python shows when the library is
//!   missing.
//! - Picking a random pyfiglet font chooses among all six fonts. Python's `choices[:-1]` meant to
//!   drop "random" but dropped `starwars`.
//! - The calendar takes today's date as an argument (the core has no clock).

use std::collections::BTreeMap;
use std::sync::OnceLock;

use serde::{Deserialize, Serialize};

use super::wrap::py_center;
use crate::rng::Rng;

/// Fonts offered for the pyfiglet source, in UI order (the UI adds "random").
pub const PYFIGLET_FONTS: [&str; 6] = ["standard", "slant", "doom", "big", "banner3-D", "starwars"];
/// Fonts offered for the `art` source, in UI order (the UI adds "random").
pub const ART_FONTS: [&str; 2] = ["block", "small"];
/// Text the pyfiglet/art renders were baked for.
pub const BAKED_TEXT: &str = "PYXEL";

#[derive(Deserialize)]
struct HeaderData {
    asciiart_files: BTreeMap<String, Vec<String>>,
    #[serde(rename = "pyfiglet_PYXEL")]
    pyfiglet: BTreeMap<String, Vec<String>>,
    #[serde(rename = "art_PYXEL")]
    art: BTreeMap<String, Vec<String>>,
}

fn data() -> &'static HeaderData {
    static DATA: OnceLock<HeaderData> = OnceLock::new();
    DATA.get_or_init(|| {
        serde_json::from_str(include_str!("../../data/text/ascii_headers.json"))
            .expect("bundled ascii_headers.json is valid")
    })
}

/// The baked `assets/asciiart/*.txt` banners as `(file stem, lines)`, sorted by name.
pub fn ascii_art_files() -> Vec<(&'static str, &'static [String])> {
    data().asciiart_files.iter().map(|(k, v)| (k.as_str(), v.as_slice())).collect()
}

/// Where the header lines come from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum HeaderSource {
    /// Pre-rendered banners (`assets/asciiart`).
    #[default]
    Files,
    /// FIGlet fonts (`pyfiglet` in Python).
    Pyfiglet,
    /// The `art` library's fonts.
    Art,
}

/// Header settings (the `ascii_*` fields of `MenuState`). Font names may be `"random"`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct HeaderConfig {
    pub source: HeaderSource,
    pub text: String,
    pub pyfiglet_font: String,
    pub art_font: String,
}

impl Default for HeaderConfig {
    fn default() -> Self {
        Self {
            source: HeaderSource::Files,
            text: BAKED_TEXT.to_string(),
            pyfiglet_font: "standard".to_string(),
            art_font: "block".to_string(),
        }
    }
}

/// The 3-line fallback: `"="*30`, `f"  {text}  ".center(30)`, `"="*30`.
pub fn simple_banner(text: &str) -> Vec<String> {
    let rule = "=".repeat(30);
    vec![rule.clone(), py_center(&format!("  {text}  "), 30), rule]
}

/// Generates header lines for `cfg`.
///
/// `shuffle` (or a font of `"random"`) picks a random font/banner and, for the font sources,
/// stores the chosen font back into `cfg` like Python does.
pub fn generate_header(cfg: &mut HeaderConfig, shuffle: bool, rng: &mut Rng) -> Vec<String> {
    let d = data();
    match cfg.source {
        HeaderSource::Files => {
            let files: Vec<&Vec<String>> = d.asciiart_files.values().collect();
            let pick = if shuffle { rng.below(files.len().max(1)) } else { 0 };
            files.get(pick).map(|l| l.to_vec()).unwrap_or_else(|| simple_banner(&cfg.text))
        }
        HeaderSource::Pyfiglet => {
            if shuffle || cfg.pyfiglet_font == "random" {
                cfg.pyfiglet_font = PYFIGLET_FONTS[rng.below(PYFIGLET_FONTS.len())].to_string();
            }
            baked(&d.pyfiglet, &cfg.pyfiglet_font, &cfg.text)
        }
        HeaderSource::Art => {
            if shuffle || cfg.art_font == "random" {
                cfg.art_font = ART_FONTS[rng.below(ART_FONTS.len())].to_string();
            }
            baked(&d.art, &cfg.art_font, &cfg.text)
        }
    }
}

fn baked(renders: &BTreeMap<String, Vec<String>>, font: &str, text: &str) -> Vec<String> {
    match renders.get(font) {
        Some(lines) if text == BAKED_TEXT => lines.clone(),
        _ => simple_banner(text),
    }
}

/// A calendar date (proleptic Gregorian).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct CivilDate {
    pub year: i32,
    /// 1..=12
    pub month: u32,
    /// 1..=31
    pub day: u32,
}

const MONTH_NAMES: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];

fn days_in_month(year: i32, month: u32) -> u32 {
    match month {
        2 if (year % 4 == 0 && year % 100 != 0) || year % 400 == 0 => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

/// Weekday with Monday = 0 (Howard Hinnant's days-from-civil).
fn weekday(year: i32, month: u32, day: u32) -> u32 {
    let y = i64::from(year) - i64::from(month <= 2);
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let m = i64::from(month);
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + i64::from(day) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468; // 1970-01-01 was a Thursday (3)
    (days + 3).rem_euclid(7) as u32
}

/// Python `calendar.monthcalendar`: Monday-first weeks, 0 outside the month.
fn month_weeks(year: i32, month: u32) -> Vec<[u32; 7]> {
    let first = weekday(year, month, 1) as usize;
    let n = days_in_month(year, month);
    let mut weeks = vec![[0u32; 7]];
    let mut col = first;
    for d in 1..=n {
        if col == 7 {
            weeks.push([0; 7]);
            col = 0;
        }
        weeks.last_mut().expect("non-empty")[col] = d;
        col += 1;
    }
    weeks
}

/// The month calendar appended under the header (`_generate_calendar`). `compact` is the
/// default 3-column style (`[d]` marks today); the full style uses 4 columns and `>dd<`.
/// Returns no lines for an invalid month.
pub fn calendar_lines(today: CivilDate, compact: bool) -> Vec<String> {
    if !(1..=12).contains(&today.month) {
        return Vec::new();
    }
    let name = MONTH_NAMES[today.month as usize - 1];
    let mut lines = Vec::new();
    if compact {
        lines.push(py_center(&format!("{name} {}", today.year), 21));
        lines.push("Mo Tu We Th Fr Sa Su".to_string());
    } else {
        lines.push(py_center(&format!("    {name} {}    ", today.year), 25));
        lines.push("Mo  Tu  We  Th  Fr  Sa  Su".to_string());
    }
    for week in month_weeks(today.year, today.month) {
        let mut row = String::new();
        for d in week {
            row += &match (d, compact) {
                (0, true) => "   ".to_string(),
                (0, false) => "    ".to_string(),
                (d, true) if d == today.day => format!("{:>3}", format!("[{d}]")),
                (d, true) => format!("{d:2} "),
                (d, false) if d == today.day => py_center(&format!(">{d:2}<"), 4),
                (d, false) => format!("{d:2}  "),
            };
        }
        lines.push(row.trim_end().to_string());
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn baked_data_is_complete() {
        assert_eq!(ascii_art_files().len(), 17);
        assert_eq!(ascii_art_files()[0].0, "art_5lineoblique");
        for f in PYFIGLET_FONTS {
            assert!(data().pyfiglet.contains_key(f), "{f}");
        }
        for f in ART_FONTS {
            assert!(data().art.contains_key(f), "{f}");
        }
    }

    #[test]
    fn fallback_banner_matches_python() {
        assert_eq!(
            simple_banner("PYXEL"),
            ["=".repeat(30), "            PYXEL             ".to_string(), "=".repeat(30)]
        );
    }

    #[test]
    fn sources() {
        let mut rng = Rng::new(7);
        let mut cfg = HeaderConfig::default();
        assert_eq!(generate_header(&mut cfg, false, &mut rng), ascii_art_files()[0].1);
        cfg.source = HeaderSource::Pyfiglet;
        assert_eq!(generate_header(&mut cfg, false, &mut rng)[0], " ______   ____  _______ _     ");
        cfg.text = "HI".into();
        assert_eq!(generate_header(&mut cfg, false, &mut rng), simple_banner("HI"));
        cfg.pyfiglet_font = "random".into();
        generate_header(&mut cfg, false, &mut rng);
        assert!(PYFIGLET_FONTS.contains(&cfg.pyfiglet_font.as_str()));
        cfg.source = HeaderSource::Art;
        cfg.text = BAKED_TEXT.into();
        assert_eq!(generate_header(&mut cfg, false, &mut rng).len(), 12); // block
    }

    #[test]
    fn calendar_matches_python_format() {
        // Python 3.11, today = 2026-11-02 (a Monday), compact.
        let lines = calendar_lines(CivilDate { year: 2026, month: 11, day: 2 }, true);
        assert_eq!(
            lines,
            [
                "    November 2026    ",
                "Mo Tu We Th Fr Sa Su",
                "                   1",
                "[2] 3  4  5  6  7  8",
                " 9 10 11 12 13 14 15",
                "16 17 18 19 20 21 22",
                "23 24 25 26 27 28 29",
                "30",
            ]
        );
        let lines = calendar_lines(CivilDate { year: 2024, month: 2, day: 15 }, true);
        assert_eq!(lines[4], "12 13 14 [15]16 17 18");
        let full = calendar_lines(CivilDate { year: 2024, month: 2, day: 5 }, false);
        assert_eq!(full[0], "      February 2024      ");
        assert_eq!(full[3], "> 5< 6   7   8   9  10  11");
    }

    #[test]
    fn weekdays() {
        assert_eq!(weekday(1970, 1, 1), 3);
        assert_eq!(weekday(2026, 11, 2), 0);
        assert_eq!(weekday(2000, 2, 29), 1);
    }
}
