//! Error-diffusion dithering on the CPU.
//!
//! The main fragment shader handles every pixel on its own, so it cannot carry a pixel's
//! quantisation error to its neighbours. Its "Floyd-Steinberg", "Atkinson" and "Burkes" modes
//! (0, 6, 7) are noise thresholds ported 1:1 from the Python app. The real algorithms are the
//! modes from [`FIRST_MODE`] on: the renderer draws the fitted source without quantising it,
//! reads it back, and [`Diffuser::run`] diffuses it against the 16-colour palette.
//!
//! Colours are compared the way the shader compares them (Euclidean distance on the raw 0..1
//! values, first palette entry wins a tie), so a palette looks the same in every mode. The
//! colour a pixel aims for (source plus carried error) is clamped to 0..1, so the error cannot
//! run away with palettes that do not span the colour cube (a green ramp has no red to
//! give back).

/// One neighbour that receives `weight / divisor` of the error: `dx` pixels along the scan
/// direction (mirrored on right-to-left rows) and `dy` rows below.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Tap {
    pub dx: i8,
    pub dy: u8,
    pub weight: u8,
}

/// A diffusion kernel: the taps and their common divisor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Kernel {
    pub name: &'static str,
    pub divisor: u8,
    pub taps: &'static [Tap],
}

const fn t(dx: i8, dy: u8, weight: u8) -> Tap {
    Tap { dx, dy, weight }
}

/// Floyd and Steinberg (1976).
pub const FLOYD_STEINBERG: Kernel =
    Kernel { name: "Floyd-Steinberg", divisor: 16, taps: &[t(1, 0, 7), t(-1, 1, 3), t(0, 1, 5), t(1, 1, 1)] };

/// Bill Atkinson's kernel (early Macintosh). It passes on only 6/8 of the error by design,
/// which keeps highlights and shadows clean at the cost of some contrast.
pub const ATKINSON: Kernel = Kernel {
    name: "Atkinson",
    divisor: 8,
    taps: &[t(1, 0, 1), t(2, 0, 1), t(-1, 1, 1), t(0, 1, 1), t(1, 1, 1), t(0, 2, 1)],
};

/// Daniel Burkes (1988): Stucki's kernel without its third row.
pub const BURKES: Kernel = Kernel {
    name: "Burkes",
    divisor: 32,
    taps: &[t(1, 0, 8), t(2, 0, 4), t(-2, 1, 2), t(-1, 1, 4), t(0, 1, 8), t(1, 1, 4), t(2, 1, 2)],
};

/// Frankie Sierra's three-row kernel (1989).
pub const SIERRA: Kernel = Kernel {
    name: "Sierra",
    divisor: 32,
    taps: &[
        t(1, 0, 5),
        t(2, 0, 3),
        t(-2, 1, 2),
        t(-1, 1, 4),
        t(0, 1, 5),
        t(1, 1, 4),
        t(2, 1, 2),
        t(-1, 2, 2),
        t(0, 2, 3),
        t(1, 2, 2),
    ],
};

/// Sierra's two-row "filter lite" (1990).
pub const SIERRA_LITE: Kernel =
    Kernel { name: "Sierra Lite", divisor: 4, taps: &[t(1, 0, 2), t(-1, 1, 1), t(0, 1, 1)] };

/// Peter Stucki (1981).
pub const STUCKI: Kernel = Kernel {
    name: "Stucki",
    divisor: 42,
    taps: &[
        t(1, 0, 8),
        t(2, 0, 4),
        t(-2, 1, 2),
        t(-1, 1, 4),
        t(0, 1, 8),
        t(1, 1, 4),
        t(2, 1, 2),
        t(-2, 2, 1),
        t(-1, 2, 2),
        t(0, 2, 4),
        t(1, 2, 2),
        t(2, 2, 1),
    ],
};

/// Jarvis, Judice and Ninke (1976).
pub const JARVIS_JUDICE_NINKE: Kernel = Kernel {
    name: "Jarvis-Judice-Ninke",
    divisor: 48,
    taps: &[
        t(1, 0, 7),
        t(2, 0, 5),
        t(-2, 1, 3),
        t(-1, 1, 5),
        t(0, 1, 7),
        t(1, 1, 5),
        t(2, 1, 3),
        t(-2, 2, 1),
        t(-1, 2, 3),
        t(0, 2, 5),
        t(1, 2, 3),
        t(2, 2, 1),
    ],
};

/// The dither mode index of the first error-diffusion kernel (after "None", 9).
pub const FIRST_MODE: i32 = 10;

/// The kernels in dither-mode order: mode `FIRST_MODE + i` uses `KERNELS[i]`.
pub const KERNELS: [&Kernel; 7] =
    [&FLOYD_STEINBERG, &ATKINSON, &BURKES, &SIERRA, &SIERRA_LITE, &STUCKI, &JARVIS_JUDICE_NINKE];

/// Widest reach of any kernel: two pixels sideways, two rows down.
const MAX_DX: usize = 2;
const ROWS: usize = 3;

/// The kernel of an error-diffusion dither mode, `None` for the shader's modes.
pub fn kernel_for_mode(mode: i32) -> Option<&'static Kernel> {
    usize::try_from(mode - FIRST_MODE).ok().and_then(|i| KERNELS.get(i).copied())
}

/// Scanning options.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Options {
    /// Boustrophedon scan: every other row runs right to left with the kernel mirrored, which
    /// breaks up the diagonal "worms" a one-way raster scan leaves in flat areas.
    pub serpentine: bool,
    /// Share of the error passed on, 0..1. 0 is plain nearest-colour quantisation.
    pub strength: f32,
}

impl Default for Options {
    fn default() -> Self {
        Self { serpentine: true, strength: 1.0 }
    }
}

/// An RGBA8 frame, 4 bytes per pixel with tightly packed rows.
///
/// Pixels with alpha below 128 lie outside the image (the letterbox the shader paints black):
/// they come out black and take no part in the diffusion, so no error flows into or out of
/// them.
pub struct Frame<'a> {
    pub width: usize,
    pub height: usize,
    /// Rows are stored bottom row first (OpenGL read-back order). The scan still starts at the
    /// top of the picture, so error always flows down the image as it is seen.
    pub bottom_up: bool,
    pub input: &'a [u8],
    pub output: &'a mut [u8],
}

/// Reusable working memory for [`Diffuser::run`]: after the first frame of a given width it
/// does not allocate.
#[derive(Debug, Default, Clone)]
pub struct Diffuser {
    /// Error carried down to the current row and the next two (a ring of three rows), one
    /// RGB cell per pixel, with `MAX_DX` spare cells on both sides so the taps need no bounds
    /// checks. Error along the current row is kept in registers.
    err: Vec<V4>,
}

/// An RGB colour plus an unused lane: four lanes so the arithmetic maps onto SIMD registers.
type V4 = [f32; 4];

#[inline(always)]
fn add(a: V4, b: V4) -> V4 {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2], a[3] + b[3]]
}

#[inline(always)]
fn sub(a: V4, b: V4) -> V4 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2], a[3] - b[3]]
}

#[inline(always)]
fn mul(a: V4, b: V4) -> V4 {
    [a[0] * b[0], a[1] * b[1], a[2] * b[2], a[3] * b[3]]
}

#[inline(always)]
fn scale(a: V4, s: f32) -> V4 {
    mul(a, [s; 4])
}

/// `max`/`min` rather than `clamp`: they compile to two min/max instructions, while `clamp`
/// (which also has to pass NaN through) costs ~7% of the whole diffusion. No NaN gets here.
#[inline(always)]
#[allow(clippy::manual_clamp)]
fn clamp01(a: V4) -> V4 {
    a.map(|v| v.max(0.0).min(1.0))
}

/// The palette laid out for a branch-free nearest-colour search: 16 lanes per channel (lanes
/// past the end repeat colour 0, which wins a tie by index anyway), the colours for the
/// error, and the RGBA bytes each colour is written as.
struct Palette {
    r: [f32; 16],
    g: [f32; 16],
    b: [f32; 16],
    rgb: [V4; 16],
    bytes: [[u8; 4]; 16],
}

impl Palette {
    fn new(colors: &[[f32; 3]]) -> Self {
        let colors = if colors.is_empty() { &[[0.0; 3]][..] } else { &colors[..colors.len().min(16)] };
        let at = |i: usize| colors.get(i).copied().unwrap_or(colors[0]);
        Palette {
            r: std::array::from_fn(|i| at(i)[0]),
            g: std::array::from_fn(|i| at(i)[1]),
            b: std::array::from_fn(|i| at(i)[2]),
            rgb: std::array::from_fn(|i| {
                let [r, g, b] = at(i);
                [r, g, b, 0.0]
            }),
            // What the GPU stores when the shader writes the colour to an RGBA8 target.
            bytes: std::array::from_fn(|i| {
                let [r, g, b] = at(i).map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8);
                [r, g, b, 255]
            }),
        }
    }

    /// Index of the nearest colour, the first one on a tie (the shader's `findClosestColor`).
    ///
    /// The scan is sequential, so this search is the critical path, and it runs without
    /// branches: each squared distance (non-negative, so its bit pattern sorts like the number)
    /// gets the colour index in its four lowest mantissa bits, and the smallest key wins.
    /// Distances within 2^-19 of each other (relative) count as a tie, which goes to the lower
    /// index. SIMD on aarch64 (NEON) and x86_64 (SSE2), both baseline; scalar elsewhere.
    #[inline(always)]
    fn nearest(&self, c: V4) -> usize {
        simd::nearest(self, c)
    }

    /// The portable version of [`nearest`](Self::nearest).
    #[cfg_attr(any(target_arch = "aarch64", target_arch = "x86_64"), allow(dead_code))]
    #[inline(always)]
    fn nearest_scalar(&self, c: V4) -> usize {
        let mut best = u32::MAX;
        for i in 0..16 {
            let (dr, dg, db) = (self.r[i] - c[0], self.g[i] - c[1], self.b[i] - c[2]);
            let d = dr * dr + dg * dg + db * db;
            best = best.min((d.to_bits() & !15) | i as u32);
        }
        (best & 15) as usize
    }
}

/// Lane numbers, ORed into the distance keys.
#[cfg_attr(not(any(target_arch = "aarch64", target_arch = "x86_64")), allow(dead_code))]
const LANES: [u32; 16] = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15];

#[cfg(target_arch = "aarch64")]
mod simd {
    use super::{Palette, LANES, V4};
    use std::arch::aarch64::*;

    #[inline(always)]
    pub(super) fn nearest(p: &Palette, c: V4) -> usize {
        // SAFETY: NEON is part of the aarch64 baseline, and each load reads four lanes of a
        // 16-element array at offset 0, 4, 8 or 12.
        unsafe {
            let (cr, cg, cb) = (vdupq_n_f32(c[0]), vdupq_n_f32(c[1]), vdupq_n_f32(c[2]));
            let keep = vdupq_n_u32(!15);
            let key = |q: usize| {
                let dr = vsubq_f32(vld1q_f32(p.r.as_ptr().add(q * 4)), cr);
                let dg = vsubq_f32(vld1q_f32(p.g.as_ptr().add(q * 4)), cg);
                let db = vsubq_f32(vld1q_f32(p.b.as_ptr().add(q * 4)), cb);
                let d = vaddq_f32(vaddq_f32(vmulq_f32(dr, dr), vmulq_f32(dg, dg)), vmulq_f32(db, db));
                vbslq_u32(keep, vreinterpretq_u32_f32(d), vld1q_u32(LANES.as_ptr().add(q * 4)))
            };
            let best = vminq_u32(vminq_u32(key(0), key(1)), vminq_u32(key(2), key(3)));
            (vminvq_u32(best) & 15) as usize
        }
    }
}

#[cfg(target_arch = "x86_64")]
mod simd {
    use super::{Palette, LANES, V4};
    use std::arch::x86_64::*;

    /// Lane-wise minimum. SSE2 has no 32-bit integer min, but the keys have the sign bit clear
    /// (distances are non-negative), so a signed compare orders them.
    #[inline(always)]
    unsafe fn min(a: __m128i, b: __m128i) -> __m128i {
        let lt = _mm_cmplt_epi32(a, b);
        _mm_or_si128(_mm_and_si128(lt, a), _mm_andnot_si128(lt, b))
    }

    #[inline(always)]
    pub(super) fn nearest(p: &Palette, c: V4) -> usize {
        // SAFETY: SSE2 is part of the x86_64 baseline, and each unaligned load reads four lanes
        // of a 16-element array at offset 0, 4, 8 or 12.
        unsafe {
            let (cr, cg, cb) = (_mm_set1_ps(c[0]), _mm_set1_ps(c[1]), _mm_set1_ps(c[2]));
            let keep = _mm_set1_epi32(!15);
            let key = |q: usize| {
                let dr = _mm_sub_ps(_mm_loadu_ps(p.r.as_ptr().add(q * 4)), cr);
                let dg = _mm_sub_ps(_mm_loadu_ps(p.g.as_ptr().add(q * 4)), cg);
                let db = _mm_sub_ps(_mm_loadu_ps(p.b.as_ptr().add(q * 4)), cb);
                let d = _mm_add_ps(_mm_add_ps(_mm_mul_ps(dr, dr), _mm_mul_ps(dg, dg)), _mm_mul_ps(db, db));
                let lanes = _mm_loadu_si128(LANES.as_ptr().add(q * 4).cast());
                _mm_or_si128(_mm_and_si128(_mm_castps_si128(d), keep), lanes)
            };
            let m = min(min(key(0), key(1)), min(key(2), key(3)));
            let m = min(m, _mm_shuffle_epi32::<0b01_00_11_10>(m));
            let m = min(m, _mm_shuffle_epi32::<0b10_11_00_01>(m));
            (_mm_cvtsi128_si32(m) as u32 & 15) as usize
        }
    }
}

#[cfg(not(any(target_arch = "aarch64", target_arch = "x86_64")))]
mod simd {
    use super::{Palette, V4};

    #[inline(always)]
    pub(super) fn nearest(p: &Palette, c: V4) -> usize {
        p.nearest_scalar(c)
    }
}

/// Most taps of any kernel.
const MAX_TAPS: usize = 12;

/// `u8 / 255`, exactly as the division gives it.
fn unorm(v: u8) -> f32 {
    v as f32 / 255.0
}

impl Diffuser {
    /// Diffuses `frame.input` into `frame.output` against `palette` (up to 16 RGB colours in
    /// 0..1; an empty palette means black).
    ///
    /// # Panics
    /// If either buffer is not `width * height * 4` bytes.
    pub fn run(&mut self, kernel: &Kernel, palette: &[[f32; 3]], options: Options, frame: Frame<'_>) {
        let Frame { width: w, height: h, bottom_up, input, output } = frame;
        assert_eq!(input.len(), w * h * 4, "input size");
        assert_eq!(output.len(), w * h * 4, "output size");
        let pal = Palette::new(palette);
        let gain = options.strength.clamp(0.0, 1.0) / kernel.divisor as f32;
        // Taps along the row (one and two pixels ahead) go through registers; the rest,
        // (dx, rows down, weight), through the error rows.
        let (mut ahead1, mut ahead2) = (0.0, 0.0);
        let mut below = [(0isize, 0usize, 0.0f32); MAX_TAPS];
        let mut n = 0;
        for tap in kernel.taps.iter().take(MAX_TAPS) {
            let wgt = tap.weight as f32 * gain;
            match (tap.dy, tap.dx) {
                (0, 1) => ahead1 = wgt,
                (0, 2) => ahead2 = wgt,
                (dy, dx) => {
                    below[n] = (dx as isize, dy as usize, wgt);
                    n += 1;
                }
            }
        }
        let below = &below[..n];
        // Each colour times the along-row weights: the error a decision sends ahead is then
        // `want * weight - colour * weight`, so only one subtraction waits for the search.
        let ahead: [[V4; 2]; 16] = std::array::from_fn(|k| [scale(pal.rgb[k], ahead1), scale(pal.rgb[k], ahead2)]);
        let stride = w + 2 * MAX_DX;
        self.err.clear();
        self.err.resize(stride * ROWS, [0.0; 4]);

        for y in 0..h {
            // Ring of three error rows: this one and the next two.
            let rows = [y % ROWS, (y + 1) % ROWS, (y + 2) % ROWS].map(|r| r * stride);
            // The slot two rows down held the row above this one: start it empty.
            self.err[rows[2]..rows[2] + stride].fill([0.0; 4]);
            let row = if bottom_up { h - 1 - y } else { y };
            let in_row = &input[row * w * 4..(row + 1) * w * 4];
            let out_row = &mut output[row * w * 4..(row + 1) * w * 4];
            let reverse = options.serpentine && y % 2 == 1;
            let dir: isize = if reverse { -1 } else { 1 };
            // Error for the next pixel and the one after it, from this row.
            let (mut next, mut after) = ([0.0f32; 4], [0.0f32; 4]);
            for i in 0..w {
                let x = if reverse { w - 1 - i } else { i };
                let px = &in_row[x * 4..x * 4 + 4];
                let out = &mut out_row[x * 4..x * 4 + 4];
                if px[3] < 128 {
                    out.copy_from_slice(&[0, 0, 0, 255]);
                    (next, after) = (after, [0.0; 4]);
                    continue;
                }
                let col = x + MAX_DX;
                let base = add([unorm(px[0]), unorm(px[1]), unorm(px[2]), 0.0], self.err[rows[0] + col]);
                let want = clamp01(add(base, next));
                let (to_next, to_after) = (add(after, scale(want, ahead1)), scale(want, ahead2));
                let k = pal.nearest(want);
                out.copy_from_slice(&pal.bytes[k]);
                next = sub(to_next, ahead[k][0]);
                after = sub(to_after, ahead[k][1]);
                let diff = sub(want, pal.rgb[k]);
                for &(dx, dy, wgt) in below {
                    let cell = &mut self.err[rows[dy] + col.wrapping_add_signed(dir * dx)];
                    *cell = add(*cell, scale(diff, wgt));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BW: [[f32; 3]; 2] = [[0.0; 3], [1.0; 3]];

    /// The shader's `findClosestColor`, written the same way (sqrt distance, strict `<`).
    fn shader_nearest(palette: &[[f32; 3]], c: [f32; 3]) -> [u8; 3] {
        let (mut best, mut best_d) = (palette[0], 999.0f32);
        for p in palette {
            let d = ((c[0] - p[0]).powi(2) + (c[1] - p[1]).powi(2) + (c[2] - p[2]).powi(2)).sqrt();
            if d < best_d {
                (best, best_d) = (*p, d);
            }
        }
        best.map(|v| (v * 255.0).round() as u8)
    }

    fn flat(w: usize, h: usize, rgba: [u8; 4]) -> Vec<u8> {
        rgba.iter().copied().cycle().take(w * h * 4).collect()
    }

    fn run(kernel: &Kernel, palette: &[[f32; 3]], opts: Options, w: usize, h: usize, input: &[u8]) -> Vec<u8> {
        let mut out = vec![0; w * h * 4];
        Diffuser::default().run(
            kernel,
            palette,
            opts,
            Frame { width: w, height: h, bottom_up: false, input, output: &mut out },
        );
        out
    }

    /// Rows of the output as '#' (white) and '.' (black).
    fn ascii(out: &[u8], w: usize) -> Vec<String> {
        out.chunks(w * 4).map(|r| r.chunks(4).map(|p| if p[0] > 127 { '#' } else { '.' }).collect()).collect()
    }

    fn white_share(out: &[u8]) -> f64 {
        out.chunks(4).filter(|p| p[0] > 127).count() as f64 / (out.len() / 4) as f64
    }

    #[test]
    fn weights_sum_to_one_except_atkinson() {
        for k in KERNELS {
            let sum: u32 = k.taps.iter().map(|t| t.weight as u32).sum();
            let share = sum as f64 / k.divisor as f64;
            let want = if k.name == "Atkinson" { 0.75 } else { 1.0 };
            assert_eq!(share, want, "{}", k.name);
            // Causal: nothing goes back to pixels already visited.
            assert!(k.taps.iter().all(|t| t.dy > 0 || t.dx > 0), "{}", k.name);
            assert!(k.taps.iter().all(|t| t.dx.unsigned_abs() as usize <= MAX_DX && (t.dy as usize) < ROWS));
        }
    }

    #[test]
    fn modes_map_to_kernels() {
        assert_eq!(kernel_for_mode(9), None);
        assert_eq!(kernel_for_mode(-1), None);
        assert_eq!(kernel_for_mode(0), None);
        assert_eq!(kernel_for_mode(10).map(|k| k.name), Some("Floyd-Steinberg"));
        assert_eq!(kernel_for_mode(16).map(|k| k.name), Some("Jarvis-Judice-Ninke"));
        assert_eq!(kernel_for_mode(17), None);
    }

    #[test]
    fn floyd_steinberg_mid_grey_is_a_checkerboard() {
        // 0.5 grey on black and white: every pixel's error is +-0.5, so plain FS settles into
        // a checkerboard (the textbook result), half the pixels white.
        let (w, h) = (8, 6);
        let input = flat(w, h, [128, 128, 128, 255]);
        let raster = Options { serpentine: false, strength: 1.0 };
        let out = run(&FLOYD_STEINBERG, &BW, raster, w, h, &input);
        let rows = ascii(&out, w);
        assert_eq!(rows[0], "#.#.#.#.", "{rows:#?}");
        for r in &rows {
            assert_eq!(r.matches('#').count(), 4, "{rows:#?}");
        }
        for pair in rows.windows(2) {
            assert_ne!(pair[0], pair[1], "rows alternate: {rows:#?}");
        }
        assert!((white_share(&out) - 0.5).abs() < 1e-9);
    }

    #[test]
    fn every_kernel_keeps_the_mean_of_a_flat_grey() {
        let (w, h) = (64, 64);
        for level in [64u8, 128, 192] {
            let input = flat(w, h, [level, level, level, 255]);
            for k in KERNELS {
                let out = run(k, &BW, Options::default(), w, h, &input);
                let share = white_share(&out);
                let want = level as f64 / 255.0;
                // Atkinson drops a quarter of the error, so it drifts toward the extremes.
                let tolerance = if k.name == "Atkinson" { 0.08 } else { 0.02 };
                assert!((share - want).abs() < tolerance, "{} at {level}: {share}", k.name);
            }
        }
    }

    #[test]
    fn serpentine_runs_odd_rows_backwards_with_the_kernel_mirrored() {
        // Row 0 is black (no error to pass on), row 1 a flat 0.4 grey: the serpentine row 1 is
        // the raster row 1 mirrored, since it starts at the right edge and pushes error left.
        let w = 9;
        let mut input = flat(w, 1, [0, 0, 0, 255]);
        input.extend(flat(w, 1, [102, 102, 102, 255]));
        let raster = run(&FLOYD_STEINBERG, &BW, Options { serpentine: false, strength: 1.0 }, w, 2, &input);
        let serp = run(&FLOYD_STEINBERG, &BW, Options { serpentine: true, strength: 1.0 }, w, 2, &input);
        let (r1, s1) = (&ascii(&raster, w)[1], &ascii(&serp, w)[1]);
        assert_eq!(r1, ".#..#.#..");
        assert_eq!(*s1, r1.chars().rev().collect::<String>());

        // On a whole flat grey the two scans agree on the first row only.
        let (w, h) = (16, 8);
        let input = flat(w, h, [90, 90, 90, 255]);
        let raster = run(&FLOYD_STEINBERG, &BW, Options { serpentine: false, strength: 1.0 }, w, h, &input);
        let serp = run(&FLOYD_STEINBERG, &BW, Options { serpentine: true, strength: 1.0 }, w, h, &input);
        assert_eq!(raster[..w * 4], serp[..w * 4]);
        assert_ne!(raster[w * 4..], serp[w * 4..]);
    }

    #[test]
    fn strength_zero_is_nearest_colour() {
        let (w, h) = (7, 5);
        let input: Vec<u8> =
            (0..w * h).flat_map(|i| [(i * 37 % 256) as u8, (i * 91 % 256) as u8, (i * 13 % 256) as u8, 255]).collect();
        let palette = [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 0.6, 0.2], [0.3, 0.3, 1.0], [1.0, 1.0, 1.0]];
        for k in KERNELS {
            let out = run(k, &palette, Options { serpentine: true, strength: 0.0 }, w, h, &input);
            for (o, i) in out.chunks(4).zip(input.chunks(4)) {
                let c = [i[0] as f32 / 255.0, i[1] as f32 / 255.0, i[2] as f32 / 255.0];
                assert_eq!(o[..3], shader_nearest(&palette, c), "{}", k.name);
                assert_eq!(o[3], 255);
            }
        }
    }

    #[test]
    fn outside_pixels_stay_black_and_take_no_error() {
        // Left 5 columns are letterbox (alpha 0, garbage colour), the right 9 a grey image.
        let (w, h, left) = (14, 10, 5);
        let mut input = Vec::new();
        for _ in 0..h {
            for x in 0..w {
                input.extend_from_slice(&if x < left { [200, 10, 99, 0] } else { [100, 100, 100, 255] });
            }
        }
        let inner: Vec<u8> = flat(w - left, h, [100, 100, 100, 255]);
        for k in KERNELS {
            for serpentine in [false, true] {
                let opts = Options { serpentine, strength: 1.0 };
                let out = run(k, &BW, opts, w, h, &input);
                let alone = run(k, &BW, opts, w - left, h, &inner);
                for y in 0..h {
                    let row = &out[y * w * 4..(y + 1) * w * 4];
                    for x in 0..left {
                        assert_eq!(row[x * 4..x * 4 + 4], [0, 0, 0, 255], "{}", k.name);
                    }
                    // The image part comes out exactly as if the letterbox were not there.
                    let want = &alone[y * (w - left) * 4..(y + 1) * (w - left) * 4];
                    assert_eq!(&row[left * 4..], want, "{} serpentine={serpentine} row {y}", k.name);
                }
            }
        }
    }

    #[test]
    fn bottom_up_rows_scan_from_the_top_of_the_picture() {
        let (w, h) = (9, 7);
        let input: Vec<u8> = (0..w * h)
            .flat_map(|i| {
                let v = (i * 29 % 256) as u8;
                [v, v, v, 255]
            })
            .collect();
        let top_down = run(&STUCKI, &BW, Options::default(), w, h, &input);
        let flip = |b: &[u8]| -> Vec<u8> { b.chunks(w * 4).rev().flatten().copied().collect() };
        let mut out = vec![0; w * h * 4];
        let flipped = flip(&input);
        Diffuser::default().run(
            &STUCKI,
            &BW,
            Options::default(),
            Frame { width: w, height: h, bottom_up: true, input: &flipped, output: &mut out },
        );
        assert_eq!(flip(&out), top_down);
    }

    #[test]
    fn diffuser_is_reusable_across_sizes() {
        let mut d = Diffuser::default();
        for (w, h) in [(5, 3), (12, 9), (5, 3)] {
            let input = flat(w, h, [77, 77, 77, 255]);
            let mut out = vec![0; w * h * 4];
            d.run(
                &SIERRA,
                &BW,
                Options::default(),
                Frame { width: w, height: h, bottom_up: false, input: &input, output: &mut out },
            );
            assert_eq!(out, run(&SIERRA, &BW, Options::default(), w, h, &input));
        }
    }

    #[test]
    fn simd_search_matches_the_scalar_and_the_shader() {
        let mut rng = crate::rng::Rng::new(7);
        let mut f = || rng.next_f64() as f32;
        for n in [1, 2, 5, 16] {
            for _ in 0..200 {
                let colors: Vec<[f32; 3]> = (0..n).map(|_| [f(), f(), f()]).collect();
                let pal = Palette::new(&colors);
                for _ in 0..50 {
                    let c = [f(), f(), f(), 0.0];
                    let k = pal.nearest(c);
                    assert_eq!(k, pal.nearest_scalar(c));
                    let want = shader_nearest(&colors, [c[0], c[1], c[2]]);
                    if pal.bytes[k][..3] != want {
                        // Only a near-tie may go the other way.
                        let d = |p: [f32; 3]| (0..3).map(|i| (p[i] - c[i]).powi(2)).sum::<f32>();
                        let other = colors.iter().find(|p| p.map(|v| (v * 255.0).round() as u8) == want).copied();
                        let (a, b) = (d(colors[k]), d(other.unwrap_or(colors[k])));
                        assert!((a - b).abs() <= a.max(b) * 1e-5, "{colors:?} {c:?}: {a} vs {b}");
                    }
                }
            }
        }
    }

    #[test]
    fn colours_match_the_shader_bytes() {
        // A palette colour comes out as the byte the GPU writes for it (round to nearest).
        let palette = [[0.5, 0.25, 0.75]];
        let out = run(&FLOYD_STEINBERG, &palette, Options::default(), 1, 1, &[1, 2, 3, 255]);
        assert_eq!(out, [128, 64, 191, 255]);
        // An empty palette is black.
        assert_eq!(run(&FLOYD_STEINBERG, &[], Options::default(), 1, 1, &[255, 255, 255, 255]), [0, 0, 0, 255]);
    }
}
