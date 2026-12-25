//! Pixel comparison of the text overlays against PNGs rendered by the Python app's
//! `create_text_texture` / `create_menu_texture`.
//!
//! - `tests/golden/manifest.json`: the reference cases extracted with the port spec.
//! - `tests/golden/extra_manifest.json`: more cases rendered by the same Python functions for
//!   paths the reference set does not reach (menu WordArt, wrapping, `text`/`off` blink, the
//!   integer box-width path at 900 px, a 4-colour adaptive palette, missing glyphs, a degenerate
//!   12 px strip, the text-article renderer, and the intended `LABEL < VALUE >` inline options
//!   driven end to end through `MenuSystem`).

use std::path::{Path, PathBuf};

use dither_core::palettes;
use dither_core::text::{
    render_menu_items, render_quote_strip, render_text_leaf, BlinkMode, MenuItemsView, MenuSet, MenuSystem,
    OverlayColors, QuoteStyle, TextLeafView, WordArt,
};
use dither_core::RgbaImage;
use serde_json::Value;

fn golden_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden")
}

fn load_png(path: &Path) -> RgbaImage {
    let img = image::open(path).unwrap_or_else(|e| panic!("{}: {e}", path.display())).to_rgba8();
    RgbaImage { width: img.width(), height: img.height(), data: img.into_raw() }
}

fn palette(case: &Value) -> OverlayColors {
    if let Some(custom) = case.get("palette_colors").and_then(Value::as_array) {
        let colors: Vec<[f32; 3]> = custom
            .iter()
            .map(|c| {
                let c: Vec<f64> = serde_json::from_value(c.clone()).unwrap();
                [c[0] as f32, c[1] as f32, c[2] as f32]
            })
            .collect();
        return OverlayColors::new(&colors);
    }
    let name = case["palette"].as_str().unwrap();
    let colors = match name {
        "famous_c64" => palettes::famous()[0].colors.clone(),
        "famous_gameboy" => palettes::famous()[6].colors.clone(),
        "famous_pico8" => palettes::famous()[9].colors.clone(),
        n => {
            let rest = n.strip_prefix("grade_").unwrap_or_else(|| panic!("unknown palette {n}"));
            let split = rest.find(|c: char| c.is_ascii_digit()).expect("bits suffix");
            let (base, bits) = rest.split_at(split);
            palettes::grade(base, bits.parse().unwrap()).unwrap_or_else(|| panic!("no grade {n}")).colors.clone()
        }
    };
    OverlayColors::new(&colors)
}

fn int(v: &Value, key: &str) -> i64 {
    v[key].as_i64().unwrap_or_else(|| panic!("missing {key}"))
}

fn wordart(v: &Value) -> WordArt {
    let mut wa = WordArt::default();
    if let Some(o) = v.as_object() {
        if !o.is_empty() {
            wa = serde_json::from_value(v.clone()).expect("wordart keys");
        }
    }
    wa
}

fn strings(v: &Value) -> Vec<String> {
    v.as_array().map(|a| a.iter().map(|s| s.as_str().unwrap().to_string()).collect()).unwrap_or_default()
}

fn render_case(case: &Value) -> RgbaImage {
    let colors = palette(case);
    let (w, h) =
        (int(case, "pixel_width") as u32, case.get("pixel_height").and_then(Value::as_u64).unwrap_or(0) as u32);
    match case["kind"].as_str().unwrap() {
        "quote" => {
            let style = QuoteStyle {
                gradient_top_idx: int(case, "gradient_top_idx") as i32,
                gradient_bottom_idx: int(case, "gradient_bottom_idx") as i32,
                wordart: wordart(&case["wordart"]),
            };
            render_quote_strip(
                case["text"].as_str().unwrap(),
                int(case, "pixel_width") as u32,
                int(case, "scroll_offset") as i32,
                &style,
                &colors,
            )
        }
        "menu" => {
            // Python never rendered the inline option suffix (manifest `inline_options` is passed
            // without indices), so the labels are drawn as-is.
            let items = strings(&case["items"]);
            let header = strings(&case["ascii_lines"]);
            let wa = case.get("wordart").map(wordart).unwrap_or_default();
            let mode = match case["selected_blink_mode"].as_str().unwrap() {
                "invert" => BlinkMode::Invert,
                "text" => BlinkMode::Text,
                _ => BlinkMode::Off,
            };
            let view = MenuItemsView {
                items: &items,
                selected: int(case, "selected_index") as usize,
                blink_on: int(case, "blink_phase") == 1,
                blink_mode: mode,
                line_gap: int(case, "line_gap") as i32,
                gradient: case["gradient_enabled"].as_bool().unwrap(),
                header: &header,
                wordart: &wa,
            };
            render_menu_items(&view, w, h, &colors)
        }
        "leaf" => {
            let wa = wordart(&case["wordart"]);
            let view = TextLeafView {
                text: case["text"].as_str().unwrap(),
                scroll: int(case, "scroll") as usize,
                selected: true,
                line_gap: int(case, "line_gap") as i32,
                leaf_line_gap: int(case, "leaf_line_gap") as i32,
                gradient: case["gradient_enabled"].as_bool().unwrap(),
                wordart: &wa,
            };
            render_text_leaf(&view, w, h, &colors)
        }
        "menu_system" => {
            // Drive the real menu model to the state Python rendered with inline option indices.
            let mut m = MenuSystem::new(MenuSet::bundled_file_sets());
            assert!(m.select_set(int(case, "set_index") as usize));
            let go_to = |m: &mut MenuSystem, label: &str| {
                let target = m.items().iter().position(|i| i == label).unwrap_or_else(|| panic!("no item {label}"));
                while m.selected() != target {
                    m.navigate_down();
                }
            };
            for label in strings(&case["path"]) {
                go_to(&mut m, &label);
                m.confirm().expect("enters submenu");
            }
            for (label, n) in case["option_cycles"].as_object().unwrap() {
                go_to(&mut m, label);
                m.cycle_option(n.as_i64().unwrap());
            }
            let target = int(case, "selected_index") as usize;
            while m.selected() != target {
                m.navigate_down();
            }
            m.set_canvas_size(w, h);
            m.show();
            assert_eq!(m.blink_phase(), 1);
            m.render(&colors).expect("visible")
        }
        k => panic!("unknown kind {k}"),
    }
}

/// Returns the number of differing pixels; writes the actual image next to the build output on mismatch.
fn compare(name: &str, actual: &RgbaImage, expected: &RgbaImage) -> usize {
    assert_eq!((actual.width, actual.height), (expected.width, expected.height), "{name}: size");
    let diff = actual.data.chunks(4).zip(expected.data.chunks(4)).filter(|(a, b)| a != b).count();
    if diff > 0 {
        let out = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("actual_{}", name.replace('/', "_")));
        image::save_buffer(&out, &actual.data, actual.width, actual.height, image::ColorType::Rgba8).unwrap();
        eprintln!("{name}: {diff} pixels differ; actual written to {}", out.display());
    }
    diff
}

fn run_manifest(name: &str, expected_cases: usize) {
    let manifest: Value = serde_json::from_str(&std::fs::read_to_string(golden_dir().join(name)).unwrap()).unwrap();
    let cases = manifest.as_array().unwrap();
    assert_eq!(cases.len(), expected_cases);
    let mut failures = Vec::new();
    for case in cases {
        let file = case["file"].as_str().unwrap();
        let expected = load_png(&golden_dir().join(file.trim_start_matches("golden/")));
        let actual = render_case(case);
        let diff = compare(file, &actual, &expected);
        if diff > 0 {
            failures.push(format!("{file}: {diff} px"));
        }
    }
    assert!(failures.is_empty(), "golden mismatches: {failures:?}");
}

#[test]
fn python_golden_images_match_exactly() {
    run_manifest("manifest.json", 7);
}

#[test]
fn extra_python_golden_images_match_exactly() {
    run_manifest("extra_manifest.json", 11);
}

#[test]
fn golden_images_are_binary_alpha() {
    for entry in std::fs::read_dir(golden_dir()).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_some_and(|e| e == "png") {
            let img = load_png(&path);
            assert!(img.data.chunks(4).all(|p| p[3] == 0 || p[3] == 255), "{}", path.display());
        }
    }
}
