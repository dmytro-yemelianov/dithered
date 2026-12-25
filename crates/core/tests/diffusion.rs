//! Error diffusion on `assets/lisa.jpg`: quality against plain quantisation, and timing.
//!
//! Timing is printed; see it with
//! `cargo test -p dither-core --release --test diffusion -- --nocapture`
//! (add `--include-ignored` for 1024x768 and 4096x4096).

use std::time::Instant;

use dither_core::diffusion::{Diffuser, Frame, Options, FLOYD_STEINBERG, KERNELS};
use dither_core::palettes;

/// lisa.jpg resampled (nearest) to fill `w` x `h`, as RGBA with alpha 255.
fn lisa(w: usize, h: usize) -> Vec<u8> {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../assets/lisa.jpg");
    let img = image::open(path).expect("assets/lisa.jpg decodes").to_rgb8();
    let (iw, ih) = (img.width() as usize, img.height() as usize);
    let mut out = Vec::with_capacity(w * h * 4);
    for y in 0..h {
        for x in 0..w {
            let p = img.get_pixel((x * iw / w) as u32, (y * ih / h) as u32);
            out.extend_from_slice(&[p[0], p[1], p[2], 255]);
        }
    }
    out
}

fn palette() -> Vec<[f32; 3]> {
    palettes::famous()[0].colors.clone()
}

/// Mean absolute difference of a 4x4 box blur of the output against the same blur of the
/// input, in 0..255: how well the local average tone is kept.
fn tone_error(input: &[u8], output: &[u8], w: usize, h: usize) -> f64 {
    let blur = |b: &[u8], x0: usize, y0: usize, c: usize| -> f64 {
        let mut s = 0u32;
        for y in y0..y0 + 4 {
            for x in x0..x0 + 4 {
                s += b[(y * w + x) * 4 + c] as u32;
            }
        }
        s as f64 / 16.0
    };
    let (mut sum, mut n) = (0.0, 0usize);
    for y in (0..h - 4).step_by(4) {
        for x in (0..w - 4).step_by(4) {
            for c in 0..3 {
                sum += (blur(input, x, y, c) - blur(output, x, y, c)).abs();
                n += 1;
            }
        }
    }
    sum / n as f64
}

#[test]
fn diffusion_keeps_local_tone_better_than_quantisation() {
    let (w, h) = (192, 256);
    let input = lisa(w, h);
    let pal = palette();
    let mut d = Diffuser::default();
    let mut out = vec![0; w * h * 4];
    let mut run = |opts: Options| {
        d.run(
            &FLOYD_STEINBERG,
            &pal,
            opts,
            Frame { width: w, height: h, bottom_up: false, input: &input, output: &mut out },
        );
        tone_error(&input, &out, w, h)
    };
    let plain = run(Options { serpentine: true, strength: 0.0 });
    let diffused = run(Options::default());
    println!("lisa {w}x{h}: 4x4 tone error, nearest colour {plain:.2}, Floyd-Steinberg {diffused:.2}");
    assert!(diffused < plain * 0.7, "nearest {plain}, diffused {diffused}");
}

fn time(w: usize, h: usize, runs: usize) {
    let input = lisa(w, h);
    let pal = palette();
    let mut d = Diffuser::default();
    let mut out = vec![0; w * h * 4];
    let mut line = Vec::new();
    let mut names = Vec::new();
    for k in KERNELS {
        // The first run sizes the buffers.
        for i in 0..=runs {
            if i == 1 {
                line.push(Instant::now());
            }
            d.run(
                k,
                &pal,
                Options::default(),
                Frame { width: w, height: h, bottom_up: true, input: &input, output: &mut out },
            );
        }
        let ms = line.pop().map_or(0.0, |t| t.elapsed().as_secs_f64() * 1e3 / runs as f64);
        names.push(format!("{} {ms:.3} ms", k.name));
    }
    println!("diffusion {w}x{h}, 16 colours: {}", names.join(", "));
}

#[test]
fn timing_default_canvases() {
    let runs = if cfg!(debug_assertions) { 1 } else { 50 };
    time(192, 256, runs);
    time(256, 192, runs);
}

#[test]
#[ignore = "slow in debug builds; run with --release --include-ignored"]
fn timing_large_canvases() {
    time(1024, 768, 10);
    time(4096, 4096, 1);
}
