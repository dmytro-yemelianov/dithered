//! Palettes (port of `assets/palettes.py` and `modules/manager_palette.py`).
//!
//! The data (famous palettes, the 15 colour-grade bases at 1/2/4/8 bits) was exported from
//! the Python module to `data/palettes.json`, so both versions use identical colours.

use std::collections::BTreeMap;
use std::sync::OnceLock;

use serde::Deserialize;

pub type Rgb = [f32; 3];

pub const PALETTE_MODES: [&str; 3] = ["Famous palettes", "Color-grade", "Adaptive"];
pub const FAMOUS: usize = 0;
pub const COLOR_GRADE: usize = 1;
pub const ADAPTIVE: usize = 2;

#[derive(Debug, Clone, Deserialize)]
pub struct NamedPalette {
    pub name: String,
    pub colors: Vec<Rgb>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct GradeBase {
    pub name: String,
    pub rgb: Rgb,
}

#[derive(Debug, Clone, Deserialize)]
pub struct GradePalette {
    pub colors: Vec<Rgb>,
    /// 8-bit colours used for text overlays (quotes, menus) in this grade.
    #[serde(default)]
    pub overlay_u8: Vec<[u8; 3]>,
}

#[derive(Debug, Deserialize)]
struct Famous {
    default_index: usize,
    palettes: Vec<NamedPalette>,
}

#[derive(Debug, Deserialize)]
struct ColorGrade {
    bases: Vec<GradeBase>,
    default_base_index: usize,
    bitness_values: Vec<u32>,
    default_bitness: u32,
    palettes: BTreeMap<String, GradePalette>,
}

#[derive(Debug, Deserialize)]
struct Adaptive {
    sizes: Vec<u32>,
    default_num_colors: u32,
}

#[derive(Debug, Deserialize)]
struct Data {
    default_palette_mode: usize,
    famous: Famous,
    color_grade: ColorGrade,
    adaptive: Adaptive,
}

fn data() -> &'static Data {
    static DATA: OnceLock<Data> = OnceLock::new();
    DATA.get_or_init(|| {
        serde_json::from_str(include_str!("../data/palettes.json")).expect("bundled palettes.json is valid")
    })
}

pub fn famous() -> &'static [NamedPalette] {
    &data().famous.palettes
}

pub fn grade_bases() -> &'static [GradeBase] {
    &data().color_grade.bases
}

pub fn bitness_values() -> &'static [u32] {
    &data().color_grade.bitness_values
}

pub fn adaptive_sizes() -> &'static [u32] {
    &data().adaptive.sizes
}

/// The colour-grade palette for a base colour and bit depth, e.g. ("green", 4).
pub fn grade(base: &str, bits: u32) -> Option<&'static GradePalette> {
    data().color_grade.palettes.get(&format!("{base}/{bits}"))
}

/// Startup selection (palette mode 1, Color-grade: green at 4 bits; famous index 0; 16 adaptive colours).
#[derive(Debug, Clone, PartialEq, serde::Serialize, Deserialize)]
pub struct Selection {
    pub mode: usize,
    pub famous_index: usize,
    pub grade_base: usize,
    pub grade_bits: u32,
    pub adaptive_colors: u32,
}

impl Default for Selection {
    fn default() -> Self {
        let d = data();
        Self {
            mode: d.default_palette_mode,
            famous_index: d.famous.default_index,
            grade_base: d.color_grade.default_base_index,
            grade_bits: d.color_grade.default_bitness,
            adaptive_colors: d.adaptive.default_num_colors,
        }
    }
}

impl Selection {
    /// Name shown in the UI for the active palette.
    pub fn label(&self) -> String {
        match self.mode {
            FAMOUS => famous().get(self.famous_index).map(|p| p.name.clone()).unwrap_or_default(),
            COLOR_GRADE => {
                let base = grade_bases().get(self.grade_base).map(|b| b.name.as_str()).unwrap_or("?");
                format!("{base} {}-bit", self.grade_bits)
            }
            _ => format!("Adaptive ({} colours)", self.adaptive_colors),
        }
    }

    /// The 16 colours uploaded to the shader for modes 0 and 1 (`adaptive` is passed in for mode 2).
    pub fn colors(&self, adaptive: &[Rgb]) -> Vec<Rgb> {
        let picked: Vec<Rgb> = match self.mode {
            FAMOUS => famous().get(self.famous_index).map(|p| p.colors.clone()).unwrap_or_default(),
            COLOR_GRADE => grade_bases()
                .get(self.grade_base)
                .and_then(|b| grade(&b.name, self.grade_bits))
                .map(|g| g.colors.clone())
                .unwrap_or_default(),
            _ => spread16(adaptive),
        };
        pad16(picked)
    }
}

/// The colours the shader can show of a sorted palette: at most 16, evenly spread from the first
/// (darkest) to the last (brightest). Python cut the list to its 16 darkest colours.
fn spread16(colors: &[Rgb]) -> Vec<Rgb> {
    match colors.len() {
        n if n > 16 => (0..16).map(|i| colors[i * (n - 1) / 15]).collect(),
        _ => colors.to_vec(),
    }
}

/// The shader reads exactly 16 colours; shorter palettes repeat their last colour, longer ones are cut.
pub fn pad16(mut colors: Vec<Rgb>) -> Vec<Rgb> {
    if colors.is_empty() {
        colors.push([0.0; 3]);
    }
    let last = *colors.last().unwrap();
    colors.resize(16, last);
    colors
}

// ---------------------------------------------------------------------------------------------
// Adaptive palette: k-means over sampled pixels (port of `calculate_adaptive_palette` in
// `assets/palettes.py`, which used scikit-learn's `KMeans`).
// ---------------------------------------------------------------------------------------------

use crate::rng::Rng;

/// Pixels clustered at most; larger images are sampled uniformly without replacement (as Python).
pub const ADAPTIVE_SAMPLE_SIZE: usize = 5000;
/// Python clamps the cluster count to 1..=64.
pub const ADAPTIVE_MAX_COLORS: usize = 64;
/// scikit-learn settings Python used: best of 3 k-means++ restarts, 50 Lloyd iterations, `tol=1e-2`.
const KMEANS_N_INIT: usize = 3;
const KMEANS_MAX_ITER: usize = 50;
const KMEANS_TOL: f64 = 1e-2;

type Point = [f32; 3];

/// Extracts `k` colours (clamped to 1..=64) from an RGB8 image (`width * height * 3` bytes, any
/// row order) with k-means, sorted by ascending `r + g + b` like Python.
///
/// Matches the Python pipeline: up to [`ADAPTIVE_SAMPLE_SIZE`] pixels drawn without replacement,
/// plain RGB scaled to 0..1 (no colour-space conversion), k-means++ init (greedy, `2 + ln k`
/// local trials), Lloyd iterations stopping on unchanged labels or when the summed squared centre
/// shift drops to `1e-2 *` the mean per-channel variance, best inertia of 3 restarts.
///
/// Differences, all deliberate:
/// - The sample and the restarts come from `rng`, so a fixed seed gives a fixed palette (Python's
///   sample used numpy's unseeded global RNG and changed on every call).
/// - If the sample has `k` or fewer distinct colours, those exact colours are returned (so possibly
///   fewer than `k`). scikit-learn returned duplicate centres there, and raised (Python then fell
///   back to a grey ramp) when the image had fewer pixels than `k`. The caller pads with [`pad16`].
/// - Ties in brightness keep cluster order (numpy's `argsort` is unstable).
///
/// An empty image gives Python's fallback grey ramp of `k` colours.
pub fn adaptive_palette(rgb: &[u8], width: u32, height: u32, k: usize, rng: &mut Rng) -> Vec<Rgb> {
    let k = k.clamp(1, ADAPTIVE_MAX_COLORS);
    let n = (width as usize).saturating_mul(height as usize).min(rgb.len() / 3);
    if n == 0 {
        return grey_ramp(k);
    }
    let sample = sample_pixels(&rgb[..n * 3], ADAPTIVE_SAMPLE_SIZE, rng);
    if let Some(colors) = few_distinct_colors(&sample, k) {
        return sorted_by_brightness(colors);
    }
    let points: Vec<Point> = sample.iter().map(|p| p.map(|c| c as f32 / 255.0)).collect();
    let tol = KMEANS_TOL * mean_variance(&points);
    let mut best: Option<(f64, Vec<Point>)> = None;
    for _ in 0..KMEANS_N_INIT {
        let init = kmeans_plusplus(&points, k, rng);
        let (centers, inertia) = lloyd(&points, init, tol);
        if best.as_ref().is_none_or(|(b, _)| inertia < *b) {
            best = Some((inertia, centers));
        }
    }
    sorted_by_brightness(best.map(|(_, c)| c).unwrap_or_default())
}

/// Python's `create_adaptive_palette`: `[1,1,1]` for one colour, else greys `i / (k - 1)`.
fn grey_ramp(k: usize) -> Vec<Rgb> {
    if k <= 1 {
        return vec![[1.0; 3]];
    }
    (0..k).map(|i| [(i as f64 / (k - 1) as f64) as f32; 3]).collect()
}

/// All pixels if there are at most `m`, else `m` distinct pixels chosen uniformly (Floyd's algorithm).
fn sample_pixels(rgb: &[u8], m: usize, rng: &mut Rng) -> Vec<[u8; 3]> {
    let pixel = |i: usize| [rgb[3 * i], rgb[3 * i + 1], rgb[3 * i + 2]];
    let n = rgb.len() / 3;
    if n <= m {
        return (0..n).map(pixel).collect();
    }
    let mut taken = vec![0u64; n.div_ceil(64)];
    let mut out = Vec::with_capacity(m);
    for j in n - m..n {
        let t = rng.below(j + 1);
        let pick = if taken[t / 64] >> (t % 64) & 1 == 1 { j } else { t };
        taken[pick / 64] |= 1 << (pick % 64);
        out.push(pixel(pick));
    }
    out
}

/// The distinct colours of `pixels` scaled to 0..1, if there are at most `k` of them.
fn few_distinct_colors(pixels: &[[u8; 3]], k: usize) -> Option<Vec<Point>> {
    let mut packed: Vec<u32> = pixels.iter().map(|p| u32::from_be_bytes([0, p[0], p[1], p[2]])).collect();
    packed.sort_unstable();
    packed.dedup();
    (packed.len() <= k)
        .then(|| packed.iter().map(|&c| [(c >> 16) as u8, (c >> 8) as u8, c as u8].map(|v| v as f32 / 255.0)).collect())
}

/// Python sorts the centres with `argsort(sum(centres, axis=1))`.
fn sorted_by_brightness(mut colors: Vec<Point>) -> Vec<Rgb> {
    colors.sort_by(|a, b| (a[0] + a[1] + a[2]).total_cmp(&(b[0] + b[1] + b[2])));
    colors
}

/// Mean over the channels of the per-channel (population) variance; scikit-learn scales `tol` by it.
fn mean_variance(points: &[Point]) -> f64 {
    let n = points.len() as f64;
    let mut sum = [0f64; 3];
    let mut sum_sq = [0f64; 3];
    for p in points {
        for c in 0..3 {
            let v = p[c] as f64;
            sum[c] += v;
            sum_sq[c] += v * v;
        }
    }
    (0..3).map(|c| (sum_sq[c] / n - (sum[c] / n).powi(2)).max(0.0)).sum::<f64>() / 3.0
}

#[inline]
fn dist2(a: &Point, b: &Point) -> f32 {
    let (dr, dg, db) = (a[0] - b[0], a[1] - b[1], a[2] - b[2]);
    dr * dr + dg * dg + db * db
}

/// Centres in structure-of-arrays form, so the nearest-centre scan vectorises.
struct Centers {
    r: Vec<f32>,
    g: Vec<f32>,
    b: Vec<f32>,
}

impl Centers {
    fn new(points: &[Point]) -> Self {
        Self {
            r: points.iter().map(|p| p[0]).collect(),
            g: points.iter().map(|p| p[1]).collect(),
            b: points.iter().map(|p| p[2]).collect(),
        }
    }

    /// Index and squared distance of the nearest centre (the first one on ties).
    #[inline]
    fn nearest(&self, p: &Point, scratch: &mut [f32]) -> (usize, f32) {
        let d = &mut scratch[..self.r.len()];
        for (((dj, &r), &g), &b) in d.iter_mut().zip(&self.r).zip(&self.g).zip(&self.b) {
            let (dr, dg, db) = (r - p[0], g - p[1], b - p[2]);
            *dj = dr * dr + dg * dg + db * db;
        }
        let mut best = (0, d[0]);
        for (j, &dj) in d.iter().enumerate().skip(1) {
            if dj < best.1 {
                best = (j, dj);
            }
        }
        best
    }
}

/// Greedy k-means++ as scikit-learn implements it: the first centre uniformly at random, then each
/// next one is the best (lowest total potential) of `2 + floor(ln k)` candidates sampled with
/// probability proportional to the squared distance to the nearest chosen centre.
fn kmeans_plusplus(points: &[Point], k: usize, rng: &mut Rng) -> Vec<Point> {
    let n = points.len();
    let trials = 2 + (k as f64).ln() as usize;
    let mut centers = Vec::with_capacity(k);
    let first = points[rng.below(n)];
    centers.push(first);
    let mut closest: Vec<f32> = points.iter().map(|p| dist2(p, &first)).collect();
    let mut pot: f64 = closest.iter().map(|&d| d as f64).sum();
    let mut cumsum = vec![0f64; n];
    let mut candidate_dist = vec![0f32; n];
    let mut best_dist = vec![0f32; n];
    while centers.len() < k {
        let mut acc = 0.0;
        for (c, &d) in cumsum.iter_mut().zip(&closest) {
            acc += d as f64;
            *c = acc;
        }
        let mut best: Option<(f64, usize)> = None;
        for _ in 0..trials {
            let target = rng.next_f64() * pot;
            // numpy `searchsorted(side="left")`, clipped to the last index.
            let id = cumsum.partition_point(|&c| c < target).min(n - 1);
            let cand = points[id];
            let mut cand_pot = 0f64;
            for ((out, p), &cl) in candidate_dist.iter_mut().zip(points).zip(&closest) {
                *out = dist2(p, &cand).min(cl);
                cand_pot += *out as f64;
            }
            if best.is_none_or(|(b, _)| cand_pot < b) {
                best = Some((cand_pot, id));
                std::mem::swap(&mut best_dist, &mut candidate_dist);
            }
        }
        let (best_pot, id) = best.expect("at least two trials");
        centers.push(points[id]);
        pot = best_pot;
        std::mem::swap(&mut closest, &mut best_dist);
    }
    centers
}

/// Lloyd iterations (scikit-learn's `_kmeans_single_lloyd`). Returns the centres and the inertia
/// (sum of squared distances to the nearest final centre).
fn lloyd(points: &[Point], init: Vec<Point>, tol: f64) -> (Vec<Point>, f64) {
    let k = init.len();
    let mut centers = init;
    let mut soa = Centers::new(&centers);
    let mut scratch = vec![0f32; k];
    let mut labels = vec![usize::MAX; points.len()];
    let mut sums = vec![[0f64; 3]; k];
    let mut counts = vec![0usize; k];
    for _ in 0..KMEANS_MAX_ITER {
        sums.fill([0.0; 3]);
        counts.fill(0);
        let mut changed = false;
        for (p, label) in points.iter().zip(labels.iter_mut()) {
            let (j, _) = soa.nearest(p, &mut scratch);
            changed |= *label != j;
            *label = j;
            for (s, &v) in sums[j].iter_mut().zip(p) {
                *s += v as f64;
            }
            counts[j] += 1;
        }
        if counts.contains(&0) {
            relocate_empty_clusters(points, &centers, &labels, &mut sums, &mut counts);
        }
        let mut shift = 0f64;
        for j in 0..k {
            if counts[j] == 0 {
                continue;
            }
            let next = sums[j].map(|s| (s / counts[j] as f64) as f32);
            shift += dist2(&next, &centers[j]) as f64;
            centers[j] = next;
        }
        soa = Centers::new(&centers);
        if !changed || shift <= tol {
            break;
        }
    }
    let inertia = points.iter().map(|p| soa.nearest(p, &mut scratch).1 as f64).sum();
    (centers, inertia)
}

/// scikit-learn's `_relocate_empty_clusters_dense`: each empty cluster takes over one of the points
/// farthest from their current centre (largest distance first), removed from its old cluster.
fn relocate_empty_clusters(
    points: &[Point],
    centers: &[Point],
    labels: &[usize],
    sums: &mut [[f64; 3]],
    counts: &mut [usize],
) {
    let empty: Vec<usize> = (0..counts.len()).filter(|&j| counts[j] == 0).collect();
    let mut far: Vec<(f32, usize)> =
        points.iter().zip(labels).enumerate().map(|(i, (p, &l))| (dist2(p, &centers[l]), i)).collect();
    let n_far = empty.len().min(far.len());
    if n_far < far.len() {
        far.select_nth_unstable_by(n_far, |a, b| b.0.total_cmp(&a.0));
    }
    far.truncate(n_far);
    far.sort_by(|a, b| b.0.total_cmp(&a.0));
    for (&new, &(_, i)) in empty.iter().zip(&far) {
        let old = labels[i];
        for c in 0..3 {
            let v = points[i][c] as f64;
            sums[old][c] -= v;
            sums[new][c] = v;
        }
        counts[old] -= 1;
        counts[new] = 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn data_matches_python_lists() {
        assert_eq!(famous().len(), 10);
        assert_eq!(famous()[0].name, "Commodore 64");
        assert_eq!(grade_bases().len(), 15);
        assert_eq!(bitness_values(), [1, 2, 4, 8]);
        assert_eq!(adaptive_sizes(), [1, 2, 4, 8, 16, 32, 64]);
        for b in grade_bases() {
            for &bits in bitness_values() {
                assert_eq!(grade(&b.name, bits).unwrap().colors.len(), 16, "{}/{bits}", b.name);
            }
        }
    }

    #[test]
    fn default_selection_is_green_4_bit() {
        let s = Selection::default();
        assert_eq!((s.mode, s.grade_base, s.grade_bits, s.adaptive_colors), (1, 1, 4, 16));
        assert_eq!(s.label(), "green 4-bit");
        assert_eq!(s.colors(&[]).len(), 16);
    }

    #[test]
    fn large_adaptive_palettes_keep_their_bright_colours() {
        let ramp: Vec<Rgb> = (0..64).map(|i| [i as f32 / 63.0; 3]).collect();
        let colors = Selection { mode: ADAPTIVE, adaptive_colors: 64, ..Selection::default() }.colors(&ramp);
        assert_eq!(colors.len(), 16);
        assert_eq!((colors[0], colors[15]), ([0.0; 3], [1.0; 3]));
        assert!(colors.windows(2).all(|w| w[0][0] < w[1][0]), "still sorted, no repeats: {colors:?}");
    }

    #[test]
    fn pad16_repeats_last() {
        let p = pad16(vec![[0.0; 3], [1.0; 3]]);
        assert_eq!(p.len(), 16);
        assert_eq!(p[15], [1.0; 3]);
    }
}
