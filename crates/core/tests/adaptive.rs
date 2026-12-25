//! Adaptive palette (k-means) checks, including a run on `assets/lisa.jpg`.
//!
//! Timing is printed; see it with `cargo test -p dither-core --release --test adaptive -- --nocapture`.

use std::time::Instant;

use dither_core::palettes::{adaptive_palette, adaptive_sizes, Rgb, ADAPTIVE_SAMPLE_SIZE};
use dither_core::rng::Rng;

fn solid_blocks(colors: &[[u8; 3]], w: u32, h: u32) -> Vec<u8> {
    let mut rgb = Vec::with_capacity((w * h * 3) as usize);
    for i in 0..w * h {
        rgb.extend_from_slice(&colors[i as usize * colors.len() / (w * h) as usize]);
    }
    rgb
}

fn to_f32(c: [u8; 3]) -> Rgb {
    c.map(|v| v as f32 / 255.0)
}

fn brightness(c: &Rgb) -> f32 {
    c[0] + c[1] + c[2]
}

/// A smooth gradient with many distinct colours.
fn gradient(w: u32, h: u32) -> Vec<u8> {
    let mut rgb = Vec::with_capacity((w * h * 3) as usize);
    for y in 0..h {
        for x in 0..w {
            rgb.extend_from_slice(&[(x * 255 / (w - 1)) as u8, (y * 255 / (h - 1)) as u8, ((x + y) % 256) as u8]);
        }
    }
    rgb
}

fn load_lisa() -> (Vec<u8>, u32, u32) {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../assets/lisa.jpg");
    let img = image::open(path).expect("assets/lisa.jpg decodes").to_rgb8();
    let (w, h) = img.dimensions();
    (img.into_raw(), w, h)
}

#[test]
fn two_colour_image_gives_those_two_colours() {
    let (dark, light) = ([200, 10, 30], [20, 240, 250]);
    let rgb = solid_blocks(&[light, dark], 100, 80); // 8000 px: sampled
    for k in [2, 16, 64] {
        let p = adaptive_palette(&rgb, 100, 80, k, &mut Rng::new(7));
        assert_eq!(p, vec![to_f32(dark), to_f32(light)], "k={k}");
    }
}

#[test]
fn k_larger_than_distinct_colours_returns_the_distinct_colours() {
    let colors = [[0, 0, 0], [255, 0, 0], [0, 0, 255], [255, 255, 255]];
    let rgb = solid_blocks(&colors, 40, 40);
    let p = adaptive_palette(&rgb, 40, 40, 8, &mut Rng::new(1));
    // r+g+b order; red and blue tie (1.0 each) and keep RGB-sorted order.
    assert_eq!(p, vec![to_f32([0, 0, 0]), to_f32([0, 0, 255]), to_f32([255, 0, 0]), to_f32([255, 255, 255])]);
    // Exactly k distinct colours: no clustering error at all.
    let p = adaptive_palette(&rgb, 40, 40, 4, &mut Rng::new(1));
    assert_eq!(p.len(), 4);
}

#[test]
fn fewer_pixels_than_k() {
    let rgb = [10, 20, 30, 40, 50, 60, 10, 20, 30];
    assert_eq!(adaptive_palette(&rgb, 3, 1, 16, &mut Rng::new(1)), vec![to_f32([10, 20, 30]), to_f32([40, 50, 60])]);
}

#[test]
fn empty_image_gives_python_grey_ramp() {
    assert_eq!(adaptive_palette(&[], 0, 0, 1, &mut Rng::new(1)), vec![[1.0; 3]]);
    let ramp = adaptive_palette(&[], 0, 0, 4, &mut Rng::new(1));
    assert_eq!(ramp, vec![[0.0; 3], [1.0 / 3.0; 3], [2.0 / 3.0; 3], [1.0; 3]]);
}

#[test]
fn one_colour_is_the_mean() {
    let rgb = solid_blocks(&[[0, 0, 0], [255, 255, 255]], 10, 10);
    let p = adaptive_palette(&rgb, 10, 10, 1, &mut Rng::new(3));
    assert_eq!(p.len(), 1);
    for c in p[0] {
        assert!((c - 0.5).abs() < 1e-6, "{p:?}");
    }
}

#[test]
fn every_size_gives_k_sorted_colours() {
    let (w, h) = (200, 150);
    let rgb = gradient(w, h);
    for &k in adaptive_sizes() {
        let p = adaptive_palette(&rgb, w, h, k as usize, &mut Rng::new(11));
        assert_eq!(p.len(), k as usize);
        assert!(p.windows(2).all(|c| brightness(&c[0]) <= brightness(&c[1])), "k={k} not sorted");
        assert!(p.iter().flatten().all(|v| (0.0..=1.0).contains(v)));
    }
    // Out-of-range sizes clamp to 1..=64, like Python.
    assert_eq!(adaptive_palette(&rgb, w, h, 0, &mut Rng::new(1)).len(), 1);
    assert_eq!(adaptive_palette(&rgb, w, h, 500, &mut Rng::new(1)).len(), 64);
}

#[test]
fn fixed_seed_is_deterministic() {
    let (w, h) = (300, 200); // 60 000 px, so the sample is random
    assert!((w * h) as usize > ADAPTIVE_SAMPLE_SIZE);
    let rgb = gradient(w, h);
    let a = adaptive_palette(&rgb, w, h, 16, &mut Rng::new(42));
    let b = adaptive_palette(&rgb, w, h, 16, &mut Rng::new(42));
    let c = adaptive_palette(&rgb, w, h, 16, &mut Rng::new(43));
    assert_eq!(a, b);
    assert_ne!(a, c);
}

/// Mean squared error (0..255 units) of the image quantised to the palette, over every 7th pixel.
fn quantisation_mse(rgb: &[u8], palette: &[Rgb]) -> f64 {
    let pal: Vec<[f64; 3]> = palette.iter().map(|c| c.map(|v| v as f64 * 255.0)).collect();
    let mut total = 0.0;
    let mut n = 0usize;
    for px in rgb.chunks_exact(3).step_by(7) {
        let best = pal
            .iter()
            .map(|c| (0..3).map(|i| (px[i] as f64 - c[i]).powi(2)).sum::<f64>())
            .fold(f64::INFINITY, f64::min);
        total += best;
        n += 1;
    }
    total / n as f64
}

/// Python (sklearn) palettes for lisa.jpg at k=16, three runs with numpy seeds 0, 1, 2, as 0..255
/// (from `calculate_adaptive_palette`, scaled and rounded). Python's own runs differ visibly
/// because each draws a different 5000-pixel sample.
const PYTHON_LISA_16: [[[u8; 3]; 16]; 3] = [
    [
        [13, 4, 22],
        [35, 20, 31],
        [69, 36, 23],
        [49, 38, 47],
        [70, 59, 51],
        [104, 64, 34],
        [85, 84, 68],
        [133, 93, 47],
        [102, 110, 76],
        [164, 121, 56],
        [127, 132, 88],
        [149, 152, 102],
        [190, 148, 71],
        [172, 174, 123],
        [217, 177, 89],
        [246, 214, 124],
    ],
    [
        [13, 5, 22],
        [36, 20, 32],
        [57, 41, 42],
        [89, 51, 26],
        [72, 65, 61],
        [114, 74, 47],
        [88, 98, 63],
        [133, 88, 33],
        [99, 88, 90],
        [108, 119, 76],
        [160, 117, 55],
        [131, 136, 90],
        [152, 156, 105],
        [195, 154, 72],
        [177, 177, 127],
        [237, 201, 111],
    ],
    [
        [10, 3, 20],
        [25, 13, 30],
        [53, 25, 18],
        [41, 28, 41],
        [70, 47, 34],
        [60, 49, 60],
        [103, 61, 30],
        [80, 78, 62],
        [131, 91, 47],
        [97, 105, 73],
        [123, 130, 85],
        [170, 127, 55],
        [145, 149, 99],
        [206, 164, 80],
        [169, 171, 119],
        [244, 212, 122],
    ],
];

/// Mean distance (0..255 units) from each colour of `a` to the closest colour of `b`.
fn mean_nearest_distance(a: &[Rgb], b: &[Rgb]) -> f64 {
    a.iter()
        .map(|x| {
            b.iter()
                .map(|y| (0..3).map(|i| ((x[i] - y[i]) as f64 * 255.0).powi(2)).sum::<f64>().sqrt())
                .fold(f64::INFINITY, f64::min)
        })
        .sum::<f64>()
        / a.len() as f64
}

#[test]
fn lisa_close_to_python_and_fast() {
    let (rgb, w, h) = load_lisa();
    assert_eq!((w, h), (1449, 2159));

    // Warm-up, then time each size.
    adaptive_palette(&rgb, w, h, 16, &mut Rng::new(1));
    let mut timings = Vec::new();
    for &k in adaptive_sizes() {
        let runs = if cfg!(debug_assertions) { 1 } else { 5 };
        let start = Instant::now();
        for seed in 0..runs {
            let p = adaptive_palette(&rgb, w, h, k as usize, &mut Rng::new(100 + seed));
            assert_eq!(p.len(), k as usize);
        }
        timings.push((k, start.elapsed().as_secs_f64() * 1000.0 / runs as f64));
    }
    let line: Vec<String> = timings.iter().map(|(k, ms)| format!("k={k}: {ms:.2} ms")).collect();
    println!(
        "adaptive_palette on lisa.jpg {w}x{h} ({}): {}",
        if cfg!(debug_assertions) { "debug" } else { "release" },
        line.join(", ")
    );
    if !cfg!(debug_assertions) {
        for (k, ms) in &timings {
            assert!(*ms < 50.0, "k={k} took {ms:.1} ms");
        }
    }

    // Closeness to Python: same quantisation quality, and centres about as close to Python's as
    // Python's own runs are to each other.
    let python: Vec<Vec<Rgb>> = PYTHON_LISA_16.iter().map(|p| p.iter().map(|&c| to_f32(c)).collect()).collect();
    let rust: Vec<Vec<Rgb>> = (0..3).map(|s| adaptive_palette(&rgb, w, h, 16, &mut Rng::new(42 + s))).collect();
    let mse = |ps: &[Vec<Rgb>]| ps.iter().map(|p| quantisation_mse(&rgb, p)).sum::<f64>() / ps.len() as f64;
    let (mse_py, mse_rs) = (mse(&python), mse(&rust));
    let mut py_py = Vec::new();
    let mut rs_py = Vec::new();
    for (i, p) in python.iter().enumerate() {
        for (j, q) in python.iter().enumerate() {
            if i != j {
                py_py.push(mean_nearest_distance(p, q));
            }
        }
        for r in &rust {
            rs_py.push(mean_nearest_distance(r, p));
        }
    }
    let avg = |v: &[f64]| v.iter().sum::<f64>() / v.len() as f64;
    println!(
        "lisa.jpg k=16: quantisation MSE python {mse_py:.1}, rust {mse_rs:.1}; mean nearest-centre distance \
         python-python {:.2}, rust-python {:.2} (0..255 units)",
        avg(&py_py),
        avg(&rs_py)
    );
    for r in &rust {
        let bytes: Vec<[u8; 3]> = r.iter().map(|c| c.map(|v| (v * 255.0).round() as u8)).collect();
        println!("rust: {bytes:?}");
    }
    assert!(mse_rs < mse_py * 1.1, "rust MSE {mse_rs:.1} vs python {mse_py:.1}");
    assert!(avg(&rs_py) < avg(&py_py) * 1.5 + 2.0, "rust centres far from python's");
}
