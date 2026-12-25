//! "Palette" (Python `PalettePanel`): palette mode, the per-mode palette choices and the
//! dithering algorithm.

use dither_core::diffusion;
use dither_core::palettes::{self, PALETTE_MODES};
use dither_core::DITHER_MODES;
use dither_kernel::json;
use eframe::egui::{self, Color32};

use super::Cx;
use crate::services::state::{PATTERN_MODE, PATTERN_NAMES};

const BITNESS: [(u32, &str); 4] =
    [(1, "1-bit (2 shades)"), (2, "2-bit (4 shades)"), (4, "4-bit (16 shades)"), (8, "8-bit (16 shades)")];

/// `(i + step) mod n`, for the wrapping Prev/Next buttons.
pub fn wrap(i: usize, step: i64, n: usize) -> usize {
    (i as i64 + step).rem_euclid(n.max(1) as i64) as usize
}

/// `label` followed by Prev/Next buttons on one line; returns -1, +1 or 0.
fn prev_next(ui: &mut egui::Ui, id: &str, label: String) -> i64 {
    ui.push_id(id, |ui| {
        ui.horizontal(|ui| {
            ui.label(label);
            let prev = ui.button("< Prev").clicked();
            let next = ui.button("Next >").clicked();
            next as i64 - prev as i64
        })
        .inner
    })
    .inner
}

fn swatches(ui: &mut egui::Ui, colors: &[[f32; 3]]) {
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 1.0;
        for c in colors.iter().take(16) {
            let (rect, resp) = ui.allocate_exact_size(egui::vec2(14.0, 14.0), egui::Sense::hover());
            let col = Color32::from_rgb((c[0] * 255.0) as u8, (c[1] * 255.0) as u8, (c[2] * 255.0) as u8);
            ui.painter().rect_filled(rect, 0.0, col);
            resp.on_hover_text(format!("#{:02X}{:02X}{:02X}", col.r(), col.g(), col.b()));
        }
    });
}

pub fn ui(ui: &mut egui::Ui, cx: &mut Cx) {
    let p = cx.snap.palette.clone();
    let sel = &p.selection;
    let n_modes = PALETTE_MODES.len();

    let step = prev_next(ui, "mode", format!("Current: {}", PALETTE_MODES.get(sel.mode).unwrap_or(&"?")));
    if step != 0 {
        cx.send("set_palette_mode", json!({"mode": wrap(sel.mode, step, n_modes)}));
    }
    swatches(ui, &p.colors);

    ui.separator();
    ui.label("Select Palette:");
    ui.horizontal(|ui| {
        for (i, name) in PALETTE_MODES.iter().enumerate() {
            if ui.radio(sel.mode == i, *name).clicked() && sel.mode != i {
                cx.send("set_palette_mode", json!({"mode": i}));
            }
        }
    });

    ui.separator();
    match sel.mode {
        palettes::FAMOUS => {
            let famous = palettes::famous();
            ui.label("Historical Computer Palettes:");
            let name = famous.get(sel.famous_index).map(|f| f.name.as_str()).unwrap_or("?");
            let step = prev_next(ui, "famous", format!("Selected: {name}"));
            if step != 0 {
                cx.send("set_famous_palette", json!({"index": wrap(sel.famous_index, step, famous.len())}));
            }
            ui.label("Select Famous Palette:");
            egui::Grid::new("famous_grid").num_columns(2).show(ui, |ui| {
                for (i, f) in famous.iter().enumerate() {
                    if ui.radio(sel.famous_index == i, &f.name).clicked() && sel.famous_index != i {
                        cx.send("set_famous_palette", json!({"index": i}));
                    }
                    if i % 2 == 1 {
                        ui.end_row();
                    }
                }
            });
        }
        palettes::COLOR_GRADE => {
            ui.label("Color-Grade Settings:");
            ui.label("Base Color:");
            egui::Grid::new("base_grid").num_columns(5).show(ui, |ui| {
                for (i, b) in palettes::grade_bases().iter().enumerate() {
                    if ui.radio(sel.grade_base == i, &b.name).clicked() && sel.grade_base != i {
                        cx.send("set_color_grade", json!({"base": i}));
                    }
                    if i % 5 == 4 {
                        ui.end_row();
                    }
                }
            });
            ui.label("Bitness (affects number of shades):");
            for (bits, label) in BITNESS {
                if ui.radio(sel.grade_bits == bits, label).clicked() && sel.grade_bits != bits {
                    cx.send("set_color_grade", json!({"bits": bits}));
                }
            }
        }
        _ => {
            ui.label("Adaptive Palette:");
            ui.label("Number of colors:");
            ui.horizontal_wrapped(|ui| {
                for &n in palettes::adaptive_sizes() {
                    if ui.radio(sel.adaptive_colors == n, n.to_string()).clicked() && sel.adaptive_colors != n {
                        cx.send("set_adaptive_colors", json!({"count": n}));
                    }
                }
            });
            ui.horizontal(|ui| {
                if ui.add_enabled(!p.computing, egui::Button::new("Recalculate (Shift+P)")).clicked() {
                    cx.send("calculate_adaptive_palette", json!({}));
                }
                if p.computing {
                    ui.spinner();
                    ui.label("computing...");
                } else if !p.adaptive_computed {
                    ui.label("not computed yet");
                }
            });
        }
    }

    ui.separator();
    let mode = cx.snap.view.dither_mode.clamp(0, DITHER_MODES.len() as i32 - 1) as usize;
    ui.label("Dithering Algorithm:");
    let step = prev_next(ui, "dither", format!("Current: {}", DITHER_MODES[mode]));
    if step != 0 {
        cx.send("cycle_dither_mode", json!({"step": step}));
    }
    ui.label("Select Algorithm:");
    let first_ed = diffusion::FIRST_MODE as usize;
    let mut radios = |ui: &mut egui::Ui, id: &str, range: std::ops::Range<usize>| {
        egui::Grid::new(id).num_columns(2).show(ui, |ui| {
            for (n, i) in range.enumerate() {
                if ui.radio(mode == i, short_name(DITHER_MODES[i])).clicked() && mode != i {
                    cx.send("set_dither_mode", json!({"mode": i}));
                }
                if n % 2 == 1 {
                    ui.end_row();
                }
            }
        });
    };
    radios(ui, "dither_grid", 0..first_ed);
    ui.label("Error diffusion (computed on the CPU):");
    radios(ui, "diffusion_grid", first_ed..DITHER_MODES.len());
    if mode >= first_ed {
        let v = &cx.snap.view;
        let mut serpentine = v.serpentine;
        if ui
            .checkbox(&mut serpentine, "Serpentine scan")
            .on_hover_text("Every other row runs right to left, which breaks up diagonal artefacts")
            .changed()
        {
            cx.send("set_diffusion", json!({"serpentine": serpentine}));
        }
        let mut strength = v.diffusion_strength;
        let slider = egui::Slider::new(&mut strength, 0.0..=1.0).fixed_decimals(2).text("Diffusion amount");
        if ui.add(slider).on_hover_text("Share of each pixel's error passed on (0 = nearest colour)").changed() {
            cx.send("set_diffusion", json!({"strength": strength}));
        }
    }
    if cx.snap.view.dither_mode == PATTERN_MODE {
        let pid = (cx.snap.view.pattern_id.max(0) as usize).min(PATTERN_NAMES.len() - 1);
        let names: Vec<String> = PATTERN_NAMES.iter().map(|s| s.to_string()).collect();
        if let Some(i) = crate::ui::widgets::combo(ui, "pattern", "Pattern (, .)", pid, &names) {
            cx.send("set_pattern", json!({"id": i}));
        }
    }
}

/// A dither mode's radio label: the error-diffusion group drops its "(error diffusion)" suffix.
fn short_name(name: &str) -> &str {
    name.strip_suffix(" (error diffusion)").unwrap_or(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wrap_goes_both_ways() {
        assert_eq!(wrap(0, -1, 3), 2);
        assert_eq!(wrap(2, 1, 3), 0);
        assert_eq!(wrap(9, 1, 10), 0);
        assert_eq!(wrap(0, 1, 0), 0);
    }

    #[test]
    fn error_diffusion_radios_drop_the_suffix() {
        assert_eq!(short_name(DITHER_MODES[10]), "Floyd-Steinberg");
        assert_eq!(short_name(DITHER_MODES[0]), "Floyd-Steinberg (noise)");
        assert_eq!(short_name(DITHER_MODES[9]), "None");
    }

    #[test]
    fn bitness_choices_are_the_supported_ones() {
        let bits: Vec<u32> = BITNESS.iter().map(|(b, _)| *b).collect();
        assert_eq!(bits, palettes::bitness_values());
    }
}
