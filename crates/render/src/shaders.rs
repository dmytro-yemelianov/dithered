//! Bundled GLSL sources, `#include` resolution and the desktop/ES header switch.
//!
//! The sources are the app's GLSL 330 shaders; the effect includes were extracted from the
//! Python effect modules (where they lived as strings). The only edit is renaming a local
//! `sample` to `tap` in `effects/bloom_glow.glsl`, since `sample` is reserved in GLSL ES.

macro_rules! bundled {
    ($($name:literal),* $(,)?) => {
        &[$(($name, include_str!(concat!("../shaders/", $name)))),*]
    };
}

/// Every bundled shader file, by the path an `#include` uses.
pub const SOURCES: &[(&str, &str)] = bundled![
    "vertex_shader.glsl",
    "fragment_shader.glsl",
    "upscale_fragment.glsl",
    "overlay_fragment.glsl",
    "old_screen_fragment.glsl",
    "afterglow_fragment.glsl",
    "ghosting_fragment.glsl",
    "burnin_fragment.glsl",
    "utils/random.glsl",
    "utils/tv_noise.glsl",
    "effects/bloom_glow.glsl",
    "effects/chromatic_aberration.glsl",
    "effects/color_bleeding.glsl",
    "effects/dropout_lines.glsl",
    "effects/film_grain.glsl",
    "effects/frame_ghosting.glsl",
    "effects/interlacing.glsl",
    "effects/magnetic_distortion.glsl",
    "effects/rf_interference.glsl",
    "effects/rolling_bars.glsl",
    "effects/screen_burnin.glsl",
    "effects/screen_flicker.glsl",
    "effects/signal_distortion.glsl",
    "effects/vhs_tracking.glsl",
];

pub fn bundled(name: &str) -> Option<&'static str> {
    SOURCES.iter().find(|(n, _)| *n == name).map(|(_, s)| *s)
}

/// Expands `#include "path"` lines recursively with `lookup` (port of `ShaderLoader._process_includes`).
/// Missing includes become a comment, as in the Python loader.
pub fn expand(text: &str, lookup: &dyn Fn(&str) -> Option<String>) -> String {
    expand_depth(text, lookup, 0)
}

fn expand_depth(text: &str, lookup: &dyn Fn(&str) -> Option<String>, depth: usize) -> String {
    let mut out = Vec::new();
    for line in text.split('\n') {
        let trimmed = line.trim();
        let path = trimmed.strip_prefix("#include").and_then(|rest| rest.split('"').nth(1));
        match path {
            Some(path) if depth < 16 => match lookup(path) {
                Some(body) => {
                    out.push(format!("// Begin include: {path}"));
                    out.push(expand_depth(&body, lookup, depth + 1));
                    out.push(format!("// End include: {path}"));
                }
                None => {
                    log::warn!("shader include not found: {path}");
                    out.push(format!("// Include not found: {path}"));
                }
            },
            _ => out.push(line.to_owned()),
        }
    }
    out.join("\n")
}

/// A bundled shader with its includes resolved.
pub fn resolve(name: &str) -> String {
    let src = bundled(name).unwrap_or_else(|| panic!("no bundled shader {name}"));
    expand(src, &|p| bundled(p).map(str::to_owned))
}

const ES_HEADER: &str = "#version 300 es\nprecision highp float;\nprecision highp int;\nprecision highp sampler2D;\n";

/// Replaces the `#version` line for the target: GLSL 330 core on desktop, GLSL ES 3.00 on
/// WebGL2/GLES (`#version 300 es` plus default precisions). Sources without a version line get one.
pub fn for_target(src: &str, es: bool) -> String {
    let body: Vec<&str> = src.split('\n').filter(|l| !l.trim_start().starts_with("#version")).collect();
    let header = if es { ES_HEADER } else { "#version 330 core\n" };
    format!("{header}{}", body.join("\n"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_program_resolves_without_missing_includes() {
        for name in ["old_screen_fragment.glsl", "fragment_shader.glsl", "vertex_shader.glsl"] {
            let src = resolve(name);
            assert!(!src.contains("// Include not found"), "{name}");
            assert!(!src.contains("#include"), "{name}");
        }
        assert!(resolve("old_screen_fragment.glsl").contains("vec3 bloomGlow("));
    }

    #[test]
    fn es_header_replaces_version() {
        let es = for_target(&resolve("vertex_shader.glsl"), true);
        assert!(es.starts_with("#version 300 es\nprecision highp float;"));
        assert_eq!(es.matches("#version").count(), 1);
        assert!(for_target("void main(){}", false).starts_with("#version 330 core\n"));
    }

    #[test]
    fn no_es_reserved_identifiers() {
        let re_words = ["sample", "input", "output", "filter", "active", "common", "partition"];
        for (name, src) in SOURCES {
            for (n, line) in src.lines().enumerate() {
                let code = line.split("//").next().unwrap_or("");
                for tok in code.split(|c: char| !(c.is_alphanumeric() || c == '_')) {
                    assert!(!re_words.contains(&tok), "{name}:{} uses reserved GLSL ES word '{tok}'", n + 1);
                }
            }
        }
    }
}
