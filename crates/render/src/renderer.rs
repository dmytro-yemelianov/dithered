//! The render pipeline (port of `rendering/renderer.py`, `DitherRenderer`).
//!
//! Per frame:
//! 1. **Main pass** into the pixel-sized target: the source (image/video texture, or a shader
//!    asset rendered into its own target first) is fitted, zoomed, panned and quantised to the
//!    16-colour palette with the selected dither threshold. Error-diffusion modes instead draw
//!    the fitted source unquantised (shader mode -1), read it back, diffuse it on the CPU
//!    ([`dither_core::diffusion`]) and copy the result in (see [`Renderer::main_pass`]).
//! 2. Quote strip (bottom, 24 px tall) and centred menu are drawn onto the pixel target.
//! 3. History buffers: afterglow, frame ghosting, screen burn-in (float accumulation).
//! 4. **Screen pass** into a window-sized target (copied to the screen by [`Renderer::present`]): bezel clear, optional pattern border, then the old-screen
//!    effects shader upscales the pixel target into the centred viewport.

use dither_core::diffusion::{self, Diffuser};
use dither_core::{EffectsState, RenderParams};
use glow::HasContext;

use crate::gl::{Filter, Program, Target, TargetFormat, Texture};
use crate::shaders::{expand, for_target, resolve};

/// Interleaved position (x, y) + texcoord (u, v) for the fullscreen quad.
const STANDARD_QUAD: [f32; 16] = [-1.0, -1.0, 0.0, 0.0, 1.0, -1.0, 1.0, 0.0, 1.0, 1.0, 1.0, 1.0, -1.0, 1.0, 0.0, 1.0];
const QUAD_INDICES: [u32; 6] = [0, 1, 2, 2, 3, 0];

/// Per-frame blend of the current frame into the burn-in buffer (~8 s time constant at 60 fps).
pub const BURNIN_ACCUMULATION_RATE: f32 = 0.002;
const AFTERGLOW_DECAY: f32 = 0.85;
const GHOSTING_DECAY: f32 = 0.7;
/// Height of the quote strip in canvas pixels.
pub const QUOTE_HEIGHT: u32 = 24;
const BEZEL: [f32; 3] = [0.1, 0.1, 0.1];

/// Content rectangle inside the window, in framebuffer pixels with a top-left origin.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Viewport {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

/// Everything one frame needs besides the textures already handed to the renderer.
pub struct Frame<'a> {
    /// Framebuffer size in pixels.
    pub window: [u32; 2],
    /// Centred content area; `None` draws over the whole window.
    pub viewport: Option<Viewport>,
    pub time: f32,
    pub params: &'a RenderParams,
    pub effects: &'a EffectsState,
    pub show_menu: bool,
    pub show_border: bool,
}

struct Quad {
    vbo: glow::Buffer,
    vao: glow::VertexArray,
}

impl Quad {
    unsafe fn new(gl: &glow::Context, ibo: glow::Buffer, vertices: &[f32; 16], usage: u32) -> Result<Self, String> {
        let vao = gl.create_vertex_array()?;
        let vbo = gl.create_buffer()?;
        gl.bind_vertex_array(Some(vao));
        gl.bind_buffer(glow::ARRAY_BUFFER, Some(vbo));
        gl.buffer_data_u8_slice(glow::ARRAY_BUFFER, bytes_of(vertices), usage);
        gl.bind_buffer(glow::ELEMENT_ARRAY_BUFFER, Some(ibo));
        gl.enable_vertex_attrib_array(0);
        gl.vertex_attrib_pointer_f32(0, 2, glow::FLOAT, false, 16, 0);
        gl.enable_vertex_attrib_array(1);
        gl.vertex_attrib_pointer_f32(1, 2, glow::FLOAT, false, 16, 8);
        gl.bind_vertex_array(None);
        Ok(Self { vbo, vao })
    }

    fn write(&self, gl: &glow::Context, vertices: &[f32; 16]) {
        unsafe {
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(self.vbo));
            gl.buffer_sub_data_u8_slice(glow::ARRAY_BUFFER, 0, bytes_of(vertices));
        }
    }

    fn draw(&self, gl: &glow::Context) {
        unsafe {
            gl.bind_vertex_array(Some(self.vao));
            gl.draw_elements(glow::TRIANGLES, 6, glow::UNSIGNED_INT, 0);
        }
    }

    fn destroy(&self, gl: &glow::Context) {
        unsafe {
            gl.delete_vertex_array(self.vao);
            gl.delete_buffer(self.vbo);
        }
    }
}

fn bytes_of(v: &[f32; 16]) -> &[u8] {
    // SAFETY: f32 has no padding and any byte pattern is a valid u8.
    unsafe { std::slice::from_raw_parts(v.as_ptr().cast::<u8>(), std::mem::size_of_val(v)) }
}

/// A user shader (`assets/shaders/*.glsl`) drawn into its own target, then dithered.
struct ShaderAsset {
    program: Program,
    uniforms: Vec<(String, Vec<f32>)>,
    inputs: Vec<(String, Texture)>,
}

/// What the source pass of an error-diffusion frame depends on. While it and the
/// [`DitherKey`] stay the same, the last result is reused without touching the GPU source.
#[derive(Clone, Copy, PartialEq)]
struct SourceKey {
    /// Bumped whenever the source content or the canvas changes.
    generation: u64,
    /// Shader assets animate: the frame time while one is active.
    time: Option<f32>,
    zoom: f32,
    pan: [f32; 2],
    aspect: f32,
}

#[derive(Clone, Copy, PartialEq)]
struct DitherKey {
    mode: i32,
    options: diffusion::Options,
    palette: [f32; 48],
}

/// CPU error-diffusion state, kept while an error-diffusion mode is selected.
#[derive(Default)]
struct Diffusion {
    diffuser: Diffuser,
    /// Read-back source pixels: this frame's, and those `output` was made from.
    input: Vec<u8>,
    previous: Vec<u8>,
    output: Vec<u8>,
    source: Option<SourceKey>,
    dither: Option<DitherKey>,
}

struct Targets {
    pixel: Target,
    afterglow: Target,
    ghosting: Target,
    burnin: [Target; 2],
    shader_asset: Target,
    temp_a: Target,
    temp_b: Target,
    /// The last error-diffusion result, copied into `pixel` on frames whose input is unchanged.
    diffused: Target,
}

impl Targets {
    unsafe fn new(gl: &glow::Context, w: u32, h: u32) -> Result<Self, String> {
        let rgba = |gl| Target::new(gl, w, h, TargetFormat::Rgba8);
        Ok(Self {
            pixel: rgba(gl)?,
            afterglow: rgba(gl)?,
            ghosting: rgba(gl)?,
            burnin: [Target::new(gl, w, h, TargetFormat::Float)?, Target::new(gl, w, h, TargetFormat::Float)?],
            shader_asset: rgba(gl)?,
            temp_a: rgba(gl)?,
            temp_b: rgba(gl)?,
            diffused: rgba(gl)?,
        })
    }

    fn destroy(&self, gl: &glow::Context) {
        for t in [
            &self.pixel,
            &self.afterglow,
            &self.ghosting,
            &self.burnin[0],
            &self.burnin[1],
            &self.shader_asset,
            &self.temp_a,
            &self.temp_b,
            &self.diffused,
        ] {
            t.destroy(gl);
        }
    }
}

pub struct Renderer {
    es: bool,
    pixel_w: u32,
    pixel_h: u32,
    main: Program,
    upscale: Program,
    overlay: Program,
    old_screen: Program,
    afterglow: Program,
    ghosting: Program,
    burnin: Program,
    ibo: glow::Buffer,
    quad: Quad,
    dyn_quad: Quad,
    targets: Targets,
    burnin_index: usize,
    current_temp: bool,
    palette: [f32; 48],
    image: Option<Texture>,
    quote: Option<Texture>,
    menu: Option<Texture>,
    border: Option<Texture>,
    white: Texture,
    shader_asset: Option<ShaderAsset>,
    /// Window-sized target the screen pass draws into; the host copies it to the screen.
    screen: Option<Target>,
    frames: u64,
    /// Changes whenever the main pass's source changes (see [`SourceKey`]).
    source_generation: u64,
    diffusion: Option<Diffusion>,
}

impl Renderer {
    /// Compiles every program and allocates the pixel-sized targets.
    ///
    /// # Safety
    /// Needs a current GL context; `es` selects GLSL ES 3.00 (WebGL2/GLES) over GLSL 330 core.
    pub unsafe fn new(gl: &glow::Context, es: bool, pixel_w: u32, pixel_h: u32) -> Result<Self, String> {
        let vs = for_target(&resolve("vertex_shader.glsl"), es);
        let prog = |frag: &str, label: &str| Program::new(gl, &vs, &for_target(&resolve(frag), es), label);
        let main = prog("fragment_shader.glsl", "main")?;
        let upscale = prog("upscale_fragment.glsl", "upscale")?;
        let overlay = prog("overlay_fragment.glsl", "overlay")?;
        let old_screen = prog("old_screen_fragment.glsl", "old_screen")?;
        let afterglow = prog("afterglow_fragment.glsl", "afterglow")?;
        let ghosting = prog("ghosting_fragment.glsl", "ghosting")?;
        let burnin = prog("burnin_fragment.glsl", "burnin")?;

        let ibo = gl.create_buffer()?;
        gl.bind_buffer(glow::ELEMENT_ARRAY_BUFFER, Some(ibo));
        let idx: &[u8] = std::slice::from_raw_parts(QUAD_INDICES.as_ptr().cast(), 24);
        gl.buffer_data_u8_slice(glow::ELEMENT_ARRAY_BUFFER, idx, glow::STATIC_DRAW);
        let quad = Quad::new(gl, ibo, &STANDARD_QUAD, glow::STATIC_DRAW)?;
        let dyn_quad = Quad::new(gl, ibo, &STANDARD_QUAD, glow::DYNAMIC_DRAW)?;
        let white = Texture::new(gl, 1, 1, 3, Some(&[255, 255, 255]), Filter::Nearest)?;
        let targets = Targets::new(gl, pixel_w, pixel_h)?;
        let mut palette = [0.0; 48];
        for (i, v) in palette.iter_mut().enumerate() {
            *v = (i / 3) as f32 / 15.0; // grey ramp until a palette is set
        }
        Ok(Self {
            es,
            pixel_w,
            pixel_h,
            main,
            upscale,
            overlay,
            old_screen,
            afterglow,
            ghosting,
            burnin,
            ibo,
            quad,
            dyn_quad,
            targets,
            burnin_index: 0,
            current_temp: true,
            palette,
            image: None,
            quote: None,
            menu: None,
            border: None,
            white,
            shader_asset: None,
            screen: None,
            frames: 0,
            source_generation: 0,
            diffusion: None,
        })
    }

    pub fn pixel_size(&self) -> (u32, u32) {
        (self.pixel_w, self.pixel_h)
    }

    pub fn is_es(&self) -> bool {
        self.es
    }

    /// Reallocates the pixel-sized targets (history buffers start black again).
    pub fn resize(&mut self, gl: &glow::Context, pixel_w: u32, pixel_h: u32) -> Result<(), String> {
        if (pixel_w, pixel_h) == (self.pixel_w, self.pixel_h) {
            return Ok(());
        }
        let targets = unsafe { Targets::new(gl, pixel_w, pixel_h)? };
        self.targets.destroy(gl);
        self.targets = targets;
        self.burnin_index = 0;
        self.pixel_w = pixel_w;
        self.pixel_h = pixel_h;
        self.source_changed();
        self.diffusion = None;
        // The quote strip is pixel_w wide; the owner re-renders it for the new width.
        if let Some(q) = self.quote.take() {
            q.destroy(gl);
        }
        Ok(())
    }

    /// Up to 16 RGB colours in 0..1; missing entries repeat the last colour.
    pub fn set_palette(&mut self, colors: &[[f32; 3]]) {
        let last = colors.last().copied().unwrap_or([0.0; 3]);
        for i in 0..16 {
            let c = colors.get(i).copied().unwrap_or(last);
            self.palette[i * 3..i * 3 + 3].copy_from_slice(&c);
        }
    }

    fn replace(
        gl: &glow::Context,
        slot: &mut Option<Texture>,
        w: u32,
        h: u32,
        channels: u32,
        data: &[u8],
        filter: Filter,
    ) -> Result<(), String> {
        match slot {
            Some(t) if t.fits(w, h, filter) => t.upload(gl, channels, Some(data)),
            _ => {
                let t = unsafe { Texture::new(gl, w, h, channels, Some(data), filter)? };
                if let Some(old) = slot.replace(t) {
                    old.destroy(gl);
                }
            }
        }
        Ok(())
    }

    /// The source image: RGB (3 channels, linear filtering, like still images) or RGBA video frames.
    pub fn set_image(
        &mut self,
        gl: &glow::Context,
        w: u32,
        h: u32,
        channels: u32,
        data: &[u8],
        filter: Filter,
    ) -> Result<(), String> {
        self.source_changed();
        Self::replace(gl, &mut self.image, w, h, channels, data, filter)
    }

    pub fn clear_image(&mut self, gl: &glow::Context) {
        self.source_changed();
        if let Some(t) = self.image.take() {
            t.destroy(gl);
        }
    }

    fn source_changed(&mut self) {
        self.source_generation = self.source_generation.wrapping_add(1);
    }

    /// RGBA quote strip, `pixel_w` × 24, row 0 at the top. `None` removes it.
    pub fn set_quote(&mut self, gl: &glow::Context, img: Option<(u32, u32, &[u8])>) -> Result<(), String> {
        Self::set_overlay(gl, &mut self.quote, img)
    }

    /// RGBA menu image drawn 1:1 at the centre of the canvas. `None` removes it.
    pub fn set_menu(&mut self, gl: &glow::Context, img: Option<(u32, u32, &[u8])>) -> Result<(), String> {
        Self::set_overlay(gl, &mut self.menu, img)
    }

    /// RGBA window-sized border image (row 0 at the top). `None` removes it.
    pub fn set_border(&mut self, gl: &glow::Context, img: Option<(u32, u32, &[u8])>) -> Result<(), String> {
        Self::set_overlay(gl, &mut self.border, img)
    }

    fn set_overlay(
        gl: &glow::Context,
        slot: &mut Option<Texture>,
        img: Option<(u32, u32, &[u8])>,
    ) -> Result<(), String> {
        match img {
            Some((w, h, data)) => Self::replace(gl, slot, w, h, 4, data, Filter::Nearest),
            None => {
                if let Some(t) = slot.take() {
                    t.destroy(gl);
                }
                Ok(())
            }
        }
    }

    /// Compiles a shader asset. `lookup` resolves its `#include`s; `uniforms` are the card's
    /// control defaults; `inputs` are RGB images for `iChannel1..3`.
    pub fn load_shader_asset(
        &mut self,
        gl: &glow::Context,
        fragment: &str,
        lookup: &dyn Fn(&str) -> Option<String>,
        uniforms: Vec<(String, Vec<f32>)>,
        inputs: Vec<(String, u32, u32, Vec<u8>)>,
    ) -> Result<(), String> {
        let vs = for_target(&resolve("vertex_shader.glsl"), self.es);
        let fs = for_target(&expand(fragment, lookup), self.es);
        let program = unsafe { Program::new(gl, &vs, &fs, "shader asset")? };
        let mut textures = Vec::new();
        for (name, w, h, rgb) in inputs {
            textures.push((name, unsafe { Texture::new(gl, w, h, 3, Some(&rgb), Filter::Linear)? }));
        }
        self.clear_shader_asset(gl);
        self.shader_asset = Some(ShaderAsset { program, uniforms, inputs: textures });
        self.source_changed();
        Ok(())
    }

    /// Updates a shader-asset uniform (a card control). Returns false if no asset has it.
    pub fn set_shader_uniform(&mut self, name: &str, values: Vec<f32>) -> bool {
        let Some(asset) = &mut self.shader_asset else { return false };
        if !asset.program.has(name) {
            return false;
        }
        match asset.uniforms.iter_mut().find(|(n, _)| n == name) {
            Some((_, v)) => *v = values,
            None => asset.uniforms.push((name.to_owned(), values)),
        }
        self.source_changed();
        true
    }

    pub fn has_shader_asset(&self) -> bool {
        self.shader_asset.is_some()
    }

    pub fn clear_shader_asset(&mut self, gl: &glow::Context) {
        self.source_changed();
        if let Some(a) = self.shader_asset.take() {
            a.program.destroy(gl);
            for (_, t) in a.inputs {
                t.destroy(gl);
            }
        }
    }

    /// Renders one frame (see the module docs for the passes).
    pub fn render(&mut self, gl: &glow::Context, frame: &Frame<'_>) {
        unsafe {
            gl.disable(glow::SCISSOR_TEST);
            gl.disable(glow::DEPTH_TEST);
            gl.disable(glow::CULL_FACE);
            gl.color_mask(true, true, true, true);
            // As in the Python renderer, alpha blending stays on for every pass; the passes
            // write opaque colour, so only the overlays actually blend. Alpha stays 1.
            gl.enable(glow::BLEND);
            gl.blend_equation(glow::FUNC_ADD);
            gl.blend_func_separate(glow::SRC_ALPHA, glow::ONE_MINUS_SRC_ALPHA, glow::ONE, glow::ONE_MINUS_SRC_ALPHA);
        }
        self.targets.pixel.clear(gl, [0.0, 0.0, 0.0, 1.0]);
        self.main_pass(gl, frame);
        if frame.params.show_quote {
            self.quote_overlay(gl);
        }
        if frame.show_menu {
            self.menu_overlay(gl);
        }
        if frame.effects.afterglow_enabled {
            self.update_afterglow(gl);
        }
        if frame.effects.frame_ghosting_enabled {
            self.update_ghosting(gl);
        }
        // Burn-in only shows with the old-screen master on, so skip the pass otherwise.
        if frame.effects.screen_burnin_enabled && frame.effects.old_screen_enabled {
            self.update_burnin(gl);
        }
        self.screen_pass(gl, frame);
        unsafe {
            // Leave the default framebuffer bound: egui paints into whatever is bound, and on
            // WebGL nothing rebinds it before the UI pass.
            gl.bind_framebuffer(glow::FRAMEBUFFER, None);
            gl.bind_vertex_array(None);
            gl.use_program(None);
            gl.active_texture(glow::TEXTURE0);
        }
        self.frames += 1;
    }

    /// The main pass. The shader's own modes quantise in [`draw_source`](Self::draw_source).
    ///
    /// Error-diffusion modes need each pixel's neighbours, which a fragment shader cannot
    /// give, so the pass draws the fitted source unquantised (letterbox marked with alpha 0),
    /// reads it back, diffuses it on the CPU against the palette and uploads the result. The
    /// result is kept in its own target: frames whose source, view, palette and options are
    /// unchanged copy it back without reading anything, and a read-back identical to the
    /// last one is not diffused again.
    fn main_pass(&mut self, gl: &glow::Context, frame: &Frame<'_>) {
        let params = frame.params;
        let Some(kernel) = params.diffusion_kernel() else {
            self.diffusion = None;
            self.draw_source(gl, frame, params.dither_mode);
            return;
        };
        if self.shader_asset.is_none() && self.image.is_none() {
            return;
        }
        let source = SourceKey {
            generation: self.source_generation,
            time: self.shader_asset.as_ref().map(|_| frame.time),
            zoom: params.zoom,
            pan: params.pan,
            aspect: params.image_aspect,
        };
        let dither = DitherKey { mode: params.dither_mode, options: params.diffusion_options(), palette: self.palette };
        let mut d = self.diffusion.take().unwrap_or_default();
        if d.source != Some(source) {
            self.targets.pixel.clear(gl, [0.0; 4]);
            self.draw_source(gl, frame, -1);
            self.targets.pixel.read_rgba(gl, &mut d.input);
            if d.input != d.previous {
                std::mem::swap(&mut d.input, &mut d.previous);
                d.dither = None;
            }
            d.source = Some(source);
        }
        if d.dither != Some(dither) {
            let colors: [[f32; 3]; 16] = std::array::from_fn(|i| [0, 1, 2].map(|c| self.palette[i * 3 + c]));
            let (w, h) = (self.pixel_w as usize, self.pixel_h as usize);
            d.output.resize(w * h * 4, 0);
            let image =
                diffusion::Frame { width: w, height: h, bottom_up: true, input: &d.previous, output: &mut d.output };
            d.diffuser.run(kernel, &colors, dither.options, image);
            self.targets.diffused.tex.write_rgba(gl, &d.output);
            d.dither = Some(dither);
        }
        self.targets.diffused.copy_to(gl, &self.targets.pixel);
        self.diffusion = Some(d);
    }

    /// Draws the source into the pixel target with the main shader in `mode` (-1: fitted but
    /// not quantised). Shader assets are rendered into their own target first.
    fn draw_source(&mut self, gl: &glow::Context, frame: &Frame<'_>, mode: i32) {
        let (pw, ph) = (self.pixel_w, self.pixel_h);
        let mut from_asset = false;
        if let Some(asset) = &self.shader_asset {
            self.targets.shader_asset.bind(gl);
            let p = &asset.program;
            p.use_program(gl);
            p.vec2(gl, "u_resolution", [pw as f32, ph as f32]);
            p.f32(gl, "u_time", frame.time);
            for (name, values) in &asset.uniforms {
                p.dynamic(gl, name, values);
            }
            // iChannel0: the current image/video, or white
            self.image.as_ref().unwrap_or(&self.white).bind(gl, 1);
            p.i32(gl, "iChannel0", 1);
            p.i32(gl, "u_shader_input0", 1);
            for (unit, (name, tex)) in (2u32..).zip(&asset.inputs) {
                tex.bind(gl, unit);
                p.i32(gl, name, unit as i32);
            }
            self.quad.draw(gl);
            from_asset = true;
        }

        self.targets.pixel.bind(gl);
        let source = if from_asset { Some(&self.targets.shader_asset.tex) } else { self.image.as_ref() };
        let Some(source) = source else { return };
        source.bind(gl, 0);
        let p = &self.main;
        let params = frame.params;
        p.use_program(gl);
        p.i32(gl, "u_texture", 0);
        p.vec3_array(gl, "u_palette", &self.palette);
        p.i32(gl, "u_dither_mode", mode);
        p.i32(gl, "u_pattern_id", params.pattern_id);
        p.vec2(gl, "u_resolution", [pw as f32, ph as f32]);
        p.f32(gl, "u_zoom", params.zoom);
        p.vec2(gl, "u_pan", params.pan);
        // A shader asset fills the canvas, so it uses the canvas aspect (no letterboxing).
        let aspect = if from_asset { pw as f32 / ph.max(1) as f32 } else { params.image_aspect };
        p.f32(gl, "u_aspect_ratio", aspect);
        if mode < 0 {
            // Write the letterbox's alpha 0 as is.
            unsafe { gl.disable(glow::BLEND) };
            self.quad.draw(gl);
            unsafe { gl.enable(glow::BLEND) };
        } else {
            self.quad.draw(gl);
        }
    }

    fn draw_overlay(&self, gl: &glow::Context, tex: &Texture, vertices: &[f32; 16]) {
        tex.bind(gl, 0);
        self.overlay.use_program(gl);
        self.overlay.i32(gl, "u_overlay_texture", 0);
        self.overlay.i32(gl, "u_flip_y", 0);
        self.dyn_quad.write(gl, vertices);
        self.dyn_quad.draw(gl);
    }

    /// Quote strip: exactly 24 canvas pixels tall at the bottom (texcoords flipped on Y).
    fn quote_overlay(&self, gl: &glow::Context) {
        let Some(tex) = &self.quote else { return };
        let top = -1.0 + 2.0 * (QUOTE_HEIGHT as f32 / self.pixel_h.max(1) as f32);
        let v = [-1.0, -1.0, 0.0, 1.0, 1.0, -1.0, 1.0, 1.0, 1.0, top, 1.0, 0.0, -1.0, top, 0.0, 0.0];
        self.targets.pixel.bind(gl);
        self.draw_overlay(gl, tex, &v);
    }

    /// Menu: drawn 1:1 in canvas pixels at the centre.
    fn menu_overlay(&self, gl: &glow::Context) {
        let Some(tex) = &self.menu else { return };
        let w = 2.0 * (tex.width as f32 / self.pixel_w.max(1) as f32);
        let h = 2.0 * (tex.height as f32 / self.pixel_h.max(1) as f32);
        let (l, r, b, t) = (-w * 0.5, w * 0.5, -h * 0.5, h * 0.5);
        let v = [l, b, 0.0, 1.0, r, b, 1.0, 1.0, r, t, 1.0, 0.0, l, t, 0.0, 0.0];
        self.targets.pixel.bind(gl);
        self.draw_overlay(gl, tex, &v);
    }

    fn update_afterglow(&mut self, gl: &glow::Context) {
        let temp = if self.current_temp { &self.targets.temp_a } else { &self.targets.temp_b };
        self.current_temp = !self.current_temp;
        self.targets.afterglow.copy_to(gl, temp);
        self.targets.afterglow.bind(gl);
        self.targets.pixel.tex.bind(gl, 0);
        temp.tex.bind(gl, 1);
        let p = &self.afterglow;
        p.use_program(gl);
        p.i32(gl, "u_current_texture", 0);
        p.i32(gl, "u_previous_texture", 1);
        p.f32(gl, "u_decay_rate", AFTERGLOW_DECAY);
        self.quad.draw(gl);
    }

    fn update_ghosting(&mut self, gl: &glow::Context) {
        // Opposite ping-pong buffer from the afterglow pass
        let temp = if self.current_temp { &self.targets.temp_b } else { &self.targets.temp_a };
        self.targets.ghosting.copy_to(gl, temp);
        self.targets.ghosting.bind(gl);
        self.targets.pixel.tex.bind(gl, 0);
        temp.tex.bind(gl, 1);
        let p = &self.ghosting;
        p.use_program(gl);
        p.i32(gl, "u_current_texture", 0);
        p.i32(gl, "u_previous_texture", 1);
        p.f32(gl, "u_decay_rate", GHOSTING_DECAY);
        self.quad.draw(gl);
    }

    fn update_burnin(&mut self, gl: &glow::Context) {
        let previous = self.burnin_index;
        self.burnin_index = 1 - self.burnin_index;
        self.targets.burnin[self.burnin_index].bind(gl);
        self.targets.pixel.tex.bind(gl, 0);
        self.targets.burnin[previous].tex.bind(gl, 1);
        let p = &self.burnin;
        p.use_program(gl);
        p.i32(gl, "u_current_texture", 0);
        p.i32(gl, "u_previous_texture", 1);
        p.f32(gl, "u_accumulation_rate", BURNIN_ACCUMULATION_RATE);
        self.quad.draw(gl);
    }

    fn screen_pass(&mut self, gl: &glow::Context, frame: &Frame<'_>) {
        let [ww, wh] = [frame.window[0].max(1) as i32, frame.window[1].max(1) as i32];
        let stale = self.screen.as_ref().is_none_or(|t| (t.tex.width, t.tex.height) != (ww as u32, wh as u32));
        if stale {
            match unsafe { Target::new(gl, ww as u32, wh as u32, TargetFormat::Rgba8) } {
                Ok(t) => {
                    if let Some(old) = self.screen.replace(t) {
                        old.destroy(gl);
                    }
                }
                Err(e) => {
                    log::error!("screen target: {e}");
                    return;
                }
            }
        }
        let Some(screen) = &self.screen else { return };
        screen.bind(gl);
        let size = match frame.viewport {
            Some(vp) => {
                unsafe {
                    gl.clear_color(BEZEL[0], BEZEL[1], BEZEL[2], 1.0);
                    gl.clear(glow::COLOR_BUFFER_BIT);
                }
                if frame.show_border {
                    if let Some(border) = &self.border {
                        self.draw_overlay(gl, border, &STANDARD_QUAD_FLIPPED);
                    }
                }
                // GL viewports have a bottom-left origin
                unsafe { gl.viewport(vp.x, wh - vp.y - vp.h, vp.w, vp.h) };
                [vp.w as f32, vp.h as f32]
            }
            None => {
                unsafe {
                    gl.clear_color(0.0, 0.0, 0.0, 1.0);
                    gl.clear(glow::COLOR_BUFFER_BIT);
                }
                [ww as f32, wh as f32]
            }
        };
        self.targets.pixel.tex.bind(gl, 0);
        self.targets.afterglow.tex.bind(gl, 1);
        self.targets.ghosting.tex.bind(gl, 2);
        self.targets.burnin[self.burnin_index].tex.bind(gl, 3);
        set_effect_uniforms(
            gl,
            &self.old_screen,
            frame.effects,
            size,
            [self.pixel_w as i32, self.pixel_h as i32],
            frame.time,
        );
        self.quad.draw(gl);
    }

    /// Copies the last rendered frame onto `dst` (egui's target: `None` = default framebuffer).
    pub fn present(&self, gl: &glow::Context, dst: Option<glow::Framebuffer>) {
        // A textured quad rather than glBlitFramebuffer: WebGL can't blit into a
        // multisampled default framebuffer.
        let Some(screen) = &self.screen else { return };
        let (w, h) = (screen.tex.width as i32, screen.tex.height as i32);
        unsafe {
            gl.disable(glow::SCISSOR_TEST);
            gl.disable(glow::BLEND);
            gl.bind_framebuffer(glow::FRAMEBUFFER, dst);
            gl.viewport(0, 0, w, h);
        }
        screen.tex.bind(gl, 0);
        self.upscale.use_program(gl);
        self.upscale.i32(gl, "u_pixel_texture", 0);
        self.quad.draw(gl);
        unsafe {
            gl.bind_vertex_array(None);
            gl.use_program(None);
        }
    }

    /// Size of the last rendered frame in framebuffer pixels.
    pub fn screen_size(&self) -> Option<(u32, u32)> {
        self.screen.as_ref().map(|t| (t.tex.width, t.tex.height))
    }

    /// Reads a rectangle of the last rendered frame as tightly packed RGB rows, top row first.
    /// `x`, `y` are framebuffer pixels from the top-left; the rectangle is clipped to the frame.
    pub fn read_screen(&self, gl: &glow::Context, x: i32, y: i32, w: u32, h: u32) -> Option<(u32, u32, Vec<u8>)> {
        let screen = self.screen.as_ref()?;
        let (sw, sh) = (screen.tex.width as i32, screen.tex.height as i32);
        let (x0, y0) = (x.clamp(0, sw), y.clamp(0, sh));
        let (x1, y1) = ((x + w as i32).clamp(0, sw), (y + h as i32).clamp(0, sh));
        let (w, h) = ((x1 - x0) as u32, (y1 - y0) as u32);
        if w == 0 || h == 0 {
            return None;
        }
        let mut buf = vec![0u8; (w * h * 4) as usize];
        unsafe {
            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(screen.fbo));
            gl.pixel_store_i32(glow::PACK_ALIGNMENT, 1);
            gl.read_pixels(
                x0,
                sh - y1,
                w as i32,
                h as i32,
                glow::RGBA,
                glow::UNSIGNED_BYTE,
                glow::PixelPackData::Slice(Some(&mut buf)),
            );
            gl.bind_framebuffer(glow::FRAMEBUFFER, None);
        }
        Some((w, h, rgba_bottom_up_to_rgb_top_down(&buf, w, h)))
    }

    /// The pixel-sized canvas (after quote/menu overlays) as RGB rows, top row first.
    pub fn read_canvas(&self, gl: &glow::Context) -> Vec<u8> {
        let mut buf = Vec::new();
        self.targets.pixel.read_rgba(gl, &mut buf);
        rgba_bottom_up_to_rgb_top_down(&buf, self.pixel_w, self.pixel_h)
    }

    pub fn frames(&self) -> u64 {
        self.frames
    }

    pub fn destroy(&mut self, gl: &glow::Context) {
        for p in
            [&self.main, &self.upscale, &self.overlay, &self.old_screen, &self.afterglow, &self.ghosting, &self.burnin]
        {
            p.destroy(gl);
        }
        self.clear_shader_asset(gl);
        for t in [self.image.take(), self.quote.take(), self.menu.take(), self.border.take()].into_iter().flatten() {
            t.destroy(gl);
        }
        self.white.destroy(gl);
        self.targets.destroy(gl);
        if let Some(t) = self.screen.take() {
            t.destroy(gl);
        }
        self.quad.destroy(gl);
        self.dyn_quad.destroy(gl);
        unsafe { gl.delete_buffer(self.ibo) };
    }
}

/// Fullscreen quad with texcoords flipped on Y, for images stored top row first.
const STANDARD_QUAD_FLIPPED: [f32; 16] =
    [-1.0, -1.0, 0.0, 1.0, 1.0, -1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 0.0, -1.0, 1.0, 0.0, 0.0];

fn rgba_bottom_up_to_rgb_top_down(buf: &[u8], w: u32, h: u32) -> Vec<u8> {
    let (w, h) = (w as usize, h as usize);
    let mut out = Vec::with_capacity(w * h * 3);
    for row in (0..h).rev() {
        for px in buf[row * w * 4..(row + 1) * w * 4].chunks_exact(4) {
            out.extend_from_slice(&px[..3]);
        }
    }
    out
}

/// Old-screen shader uniforms, as `_render_with_effects` sets them.
fn set_effect_uniforms(
    gl: &glow::Context,
    p: &Program,
    e: &EffectsState,
    resolution: [f32; 2],
    source: [i32; 2],
    time: f32,
) {
    p.use_program(gl);
    p.i32(gl, "u_pixel_texture", 0);
    p.i32(gl, "u_afterglow_texture", 1);
    p.i32(gl, "u_ghosting_texture", 2);
    p.i32(gl, "u_burnin_texture", 3);
    p.vec2(gl, "u_resolution", resolution);
    p.ivec2(gl, "u_source_resolution", source);
    p.f32(gl, "u_time", time);

    p.bool(gl, "u_old_screen_enabled", e.old_screen_enabled);
    for (name, on) in [
        ("u_enable_scanlines", e.scanlines_enabled),
        ("u_enable_pillow", e.pillow_enabled),
        ("u_enable_vignette", e.vignette_enabled),
        ("u_enable_glass", e.glass_enabled),
        ("u_enable_noise", e.noise_enabled),
        ("u_enable_analog", e.analog_enabled),
        ("u_enable_afterglow", e.afterglow_enabled),
        ("u_enable_wiggling", e.wiggling_enabled),
        ("u_enable_pixel_separation", e.pixel_separation_enabled),
        ("u_enable_chromatic_aberration", e.chromatic_aberration_enabled),
        ("u_enable_screen_flicker", e.screen_flicker_enabled),
        ("u_enable_rolling_bars", e.rolling_bars_enabled),
        ("u_enable_frame_ghosting", e.frame_ghosting_enabled),
        ("u_enable_vhs_tracking", e.vhs_tracking_enabled),
        ("u_enable_rf_interference", e.rf_interference_enabled),
        ("u_enable_dropout_lines", e.dropout_lines_enabled),
        ("u_enable_color_bleeding", e.color_bleeding_enabled),
        ("u_enable_bloom_glow", e.bloom_glow_enabled),
        ("u_enable_screen_burnin", e.screen_burnin_enabled),
        ("u_enable_interlacing", e.interlacing_enabled),
        ("u_enable_tape_desync", e.tape_desync_enabled),
        ("u_enable_horizontal_sync_loss", e.horizontal_sync_loss_enabled),
        ("u_enable_tracking_lines", e.tracking_lines_enabled),
        ("u_enable_chroma_shift", e.chroma_shift_enabled),
        ("u_enable_head_clogging", e.head_clogging_enabled),
        ("u_matrix_inner_square_enabled", e.matrix_inner_square_enabled),
    ] {
        p.bool(gl, name, on);
    }
    p.i32(gl, "u_scanlines_mode", e.scanlines_mode);
    p.i32(gl, "u_pixel_separation_mode", e.pixel_separation_mode);
    for (name, v) in [
        ("u_scanline_intensity", e.scanline_intensity),
        ("u_pillow_strength", e.pillow_strength),
        ("u_vignette_strength", e.vignette_strength),
        ("u_glass_strength", e.glass_strength),
        ("u_noise_strength", e.noise_strength),
        ("u_analog_strength", e.analog_strength),
        ("u_afterglow_strength", e.afterglow_strength),
        ("u_wiggling_strength", e.wiggling_strength),
        ("u_pixel_separation_strength", e.pixel_separation_strength),
        ("u_matrix_spacing", e.matrix_spacing),
        ("u_matrix_inner_square_size", e.matrix_inner_square_size),
        ("u_chromatic_aberration_strength", e.chromatic_aberration_strength),
        ("u_screen_flicker_strength", e.screen_flicker_strength),
        ("u_rolling_bars_strength", e.rolling_bars_strength),
        ("u_frame_ghosting_strength", e.frame_ghosting_strength),
        ("u_vhs_tracking_strength", e.vhs_tracking_strength),
        ("u_rf_interference_strength", e.rf_interference_strength),
        ("u_dropout_lines_strength", e.dropout_lines_strength),
        ("u_color_bleeding_strength", e.color_bleeding_strength),
        ("u_bloom_glow_strength", e.bloom_glow_strength),
        ("u_screen_burnin_strength", e.screen_burnin_strength),
        ("u_interlacing_strength", e.interlacing_strength),
        ("u_tape_desync_strength", e.tape_desync_strength),
        ("u_tape_desync_offset", e.tape_desync_offset),
        ("u_horizontal_sync_loss_strength", e.horizontal_sync_loss_strength),
        ("u_horizontal_sync_loss_offset", e.horizontal_sync_loss_offset),
        ("u_tape_speed_variation_strength", e.tape_speed_variation_strength),
        ("u_tracking_lines_strength", e.tracking_lines_strength),
        ("u_tracking_lines_position", e.tracking_lines_position),
        ("u_chroma_shift_strength", e.chroma_shift_strength),
        ("u_chroma_shift_horizontal", e.chroma_shift_horizontal),
        ("u_chroma_shift_vertical", e.chroma_shift_vertical),
        ("u_head_clogging_strength", e.head_clogging_strength),
    ] {
        p.f32(gl, name, v);
    }
    p.vec3(gl, "u_matrix_background_color", e.matrix_background_color);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn readback_flips_rows_and_drops_alpha() {
        // 2x2 RGBA, bottom row first: bottom = [1,2], top = [3,4]
        let px = |v: u8| [v, v, v, 255];
        let buf: Vec<u8> = [px(1), px(2), px(3), px(4)].concat();
        assert_eq!(rgba_bottom_up_to_rgb_top_down(&buf, 2, 2), vec![3, 3, 3, 4, 4, 4, 1, 1, 1, 2, 2, 2]);
    }
}
