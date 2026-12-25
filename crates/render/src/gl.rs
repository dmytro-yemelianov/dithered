//! Thin helpers over `glow`: programs with cached uniform locations, textures, render targets.

use std::cell::RefCell;
use std::collections::HashMap;

use glow::HasContext;

/// A linked program. Attribute locations are fixed: `in_position` = 0, `in_texcoord` = 1.
pub struct Program {
    pub raw: glow::Program,
    locations: RefCell<HashMap<String, Option<glow::UniformLocation>>>,
    types: HashMap<String, u32>,
}

unsafe fn compile(gl: &glow::Context, kind: u32, src: &str, label: &str) -> Result<glow::Shader, String> {
    let shader = gl.create_shader(kind)?;
    gl.shader_source(shader, src);
    gl.compile_shader(shader);
    if !gl.get_shader_compile_status(shader) {
        let log = gl.get_shader_info_log(shader);
        gl.delete_shader(shader);
        return Err(format!("{label}: compile failed: {log}"));
    }
    Ok(shader)
}

impl Program {
    /// # Safety
    /// Needs a current GL context.
    pub unsafe fn new(gl: &glow::Context, vs: &str, fs: &str, label: &str) -> Result<Self, String> {
        let v = compile(gl, glow::VERTEX_SHADER, vs, &format!("{label} (vertex)"))?;
        let f = match compile(gl, glow::FRAGMENT_SHADER, fs, &format!("{label} (fragment)")) {
            Ok(f) => f,
            Err(e) => {
                gl.delete_shader(v);
                return Err(e);
            }
        };
        let program = gl.create_program()?;
        gl.attach_shader(program, v);
        gl.attach_shader(program, f);
        gl.bind_attrib_location(program, 0, "in_position");
        gl.bind_attrib_location(program, 1, "in_texcoord");
        gl.link_program(program);
        gl.detach_shader(program, v);
        gl.detach_shader(program, f);
        gl.delete_shader(v);
        gl.delete_shader(f);
        if !gl.get_program_link_status(program) {
            let log = gl.get_program_info_log(program);
            gl.delete_program(program);
            return Err(format!("{label}: link failed: {log}"));
        }
        let mut types = HashMap::new();
        for i in 0..gl.get_active_uniforms(program) {
            if let Some(u) = gl.get_active_uniform(program, i) {
                types.insert(u.name.trim_end_matches("[0]").to_owned(), u.utype);
            }
        }
        Ok(Self { raw: program, locations: RefCell::new(HashMap::new()), types })
    }

    // Locations are Copy on desktop but not on WebGL, hence the clones.
    #[allow(clippy::clone_on_copy)]
    fn loc(&self, gl: &glow::Context, name: &str) -> Option<glow::UniformLocation> {
        if let Some(l) = self.locations.borrow().get(name) {
            return l.clone();
        }
        let l = unsafe { gl.get_uniform_location(self.raw, name) };
        self.locations.borrow_mut().insert(name.to_owned(), l.clone());
        l
    }

    /// Whether the linked program has this uniform (the compiler drops unused ones).
    pub fn has(&self, name: &str) -> bool {
        self.types.contains_key(name)
    }

    pub fn use_program(&self, gl: &glow::Context) {
        unsafe { gl.use_program(Some(self.raw)) }
    }

    pub fn i32(&self, gl: &glow::Context, name: &str, v: i32) {
        unsafe { gl.uniform_1_i32(self.loc(gl, name).as_ref(), v) }
    }
    pub fn bool(&self, gl: &glow::Context, name: &str, v: bool) {
        self.i32(gl, name, v as i32)
    }
    pub fn f32(&self, gl: &glow::Context, name: &str, v: f32) {
        unsafe { gl.uniform_1_f32(self.loc(gl, name).as_ref(), v) }
    }
    pub fn vec2(&self, gl: &glow::Context, name: &str, v: [f32; 2]) {
        unsafe { gl.uniform_2_f32(self.loc(gl, name).as_ref(), v[0], v[1]) }
    }
    pub fn ivec2(&self, gl: &glow::Context, name: &str, v: [i32; 2]) {
        unsafe { gl.uniform_2_i32(self.loc(gl, name).as_ref(), v[0], v[1]) }
    }
    pub fn vec3(&self, gl: &glow::Context, name: &str, v: [f32; 3]) {
        unsafe { gl.uniform_3_f32(self.loc(gl, name).as_ref(), v[0], v[1], v[2]) }
    }
    pub fn vec3_array(&self, gl: &glow::Context, name: &str, v: &[f32]) {
        unsafe { gl.uniform_3_f32_slice(self.loc(gl, name).as_ref(), v) }
    }

    /// Sets a uniform from loosely typed values (shader-asset card defaults, API input), using
    /// the uniform's declared GLSL type. Returns false if the program has no such uniform.
    pub fn dynamic(&self, gl: &glow::Context, name: &str, values: &[f32]) -> bool {
        let Some(&ty) = self.types.get(name) else { return false };
        let l = self.loc(gl, name);
        let v = |i: usize| values.get(i).copied().unwrap_or(0.0);
        unsafe {
            match ty {
                glow::FLOAT => gl.uniform_1_f32(l.as_ref(), v(0)),
                glow::FLOAT_VEC2 => gl.uniform_2_f32(l.as_ref(), v(0), v(1)),
                glow::FLOAT_VEC3 => gl.uniform_3_f32(l.as_ref(), v(0), v(1), v(2)),
                glow::FLOAT_VEC4 => gl.uniform_4_f32(l.as_ref(), v(0), v(1), v(2), v(3)),
                glow::INT | glow::BOOL | glow::SAMPLER_2D => gl.uniform_1_i32(l.as_ref(), v(0) as i32),
                glow::INT_VEC2 | glow::BOOL_VEC2 => gl.uniform_2_i32(l.as_ref(), v(0) as i32, v(1) as i32),
                glow::INT_VEC3 | glow::BOOL_VEC3 => gl.uniform_3_i32(l.as_ref(), v(0) as i32, v(1) as i32, v(2) as i32),
                _ => return false,
            }
        }
        true
    }

    pub fn destroy(&self, gl: &glow::Context) {
        unsafe { gl.delete_program(self.raw) }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Filter {
    Nearest,
    Linear,
}

impl Filter {
    fn gl(self) -> i32 {
        match self {
            Filter::Nearest => glow::NEAREST as i32,
            Filter::Linear => glow::LINEAR as i32,
        }
    }
}

/// A 2D texture with tightly packed rows (row 0 = first row of `data`).
pub struct Texture {
    pub raw: glow::Texture,
    pub width: u32,
    pub height: u32,
    filter: Filter,
}

impl Texture {
    /// # Safety
    /// Needs a current GL context. `data` must be `width * height * channels` bytes when given.
    pub unsafe fn new(
        gl: &glow::Context,
        width: u32,
        height: u32,
        channels: u32,
        data: Option<&[u8]>,
        filter: Filter,
    ) -> Result<Self, String> {
        let raw = gl.create_texture()?;
        let t = Self { raw, width, height, filter };
        gl.bind_texture(glow::TEXTURE_2D, Some(raw));
        set_params(gl, filter);
        if filter == Filter::Linear {
            // Source images wrap like moderngl's default (REPEAT); it decides what linear
            // filtering blends into the edge texels.
            gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_WRAP_S, glow::REPEAT as i32);
            gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_WRAP_T, glow::REPEAT as i32);
        }
        t.upload(gl, channels, data);
        Ok(t)
    }

    /// Whether an image can be uploaded into this texture instead of creating a new one: the
    /// size and the sampling (stills are linear, video frames nearest) must be the same.
    pub fn fits(&self, width: u32, height: u32, filter: Filter) -> bool {
        (self.width, self.height, self.filter) == (width, height, filter)
    }

    /// Replaces the whole image (same size).
    pub fn upload(&self, gl: &glow::Context, channels: u32, data: Option<&[u8]>) {
        let (internal, format) = match channels {
            3 => (glow::RGB8, glow::RGB),
            _ => (glow::RGBA8, glow::RGBA),
        };
        unsafe {
            gl.bind_texture(glow::TEXTURE_2D, Some(self.raw));
            gl.pixel_store_i32(glow::UNPACK_ALIGNMENT, 1);
            gl.tex_image_2d(
                glow::TEXTURE_2D,
                0,
                internal as i32,
                self.width as i32,
                self.height as i32,
                0,
                format,
                glow::UNSIGNED_BYTE,
                glow::PixelUnpackData::Slice(data),
            );
        }
    }

    /// Overwrites the whole image of an RGBA8 texture in place (no reallocation, so it stays
    /// attached to its framebuffer). `data` is `width * height * 4` bytes, row 0 first.
    pub fn write_rgba(&self, gl: &glow::Context, data: &[u8]) {
        unsafe {
            gl.bind_texture(glow::TEXTURE_2D, Some(self.raw));
            gl.pixel_store_i32(glow::UNPACK_ALIGNMENT, 1);
            gl.tex_sub_image_2d(
                glow::TEXTURE_2D,
                0,
                0,
                0,
                self.width as i32,
                self.height as i32,
                glow::RGBA,
                glow::UNSIGNED_BYTE,
                glow::PixelUnpackData::Slice(Some(data)),
            );
        }
    }

    pub fn bind(&self, gl: &glow::Context, unit: u32) {
        unsafe {
            gl.active_texture(glow::TEXTURE0 + unit);
            gl.bind_texture(glow::TEXTURE_2D, Some(self.raw));
        }
    }

    pub fn destroy(&self, gl: &glow::Context) {
        unsafe { gl.delete_texture(self.raw) }
    }
}

unsafe fn set_params(gl: &glow::Context, filter: Filter) {
    gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MIN_FILTER, filter.gl());
    gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MAG_FILTER, filter.gl());
    gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_WRAP_S, glow::CLAMP_TO_EDGE as i32);
    gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_WRAP_T, glow::CLAMP_TO_EDGE as i32);
}

/// An offscreen colour target: texture + framebuffer.
///
/// The Python app used RGB8 targets; RGB8 is not colour-renderable on WebGL2/GLES, so targets
/// are RGBA8 here with alpha kept at 1 (the passes write opaque colour), which samples the same.
pub struct Target {
    pub tex: Texture,
    pub fbo: glow::Framebuffer,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TargetFormat {
    Rgba8,
    /// Float accumulation (screen burn-in); falls back to 16-bit float, then RGBA8.
    Float,
}

impl Target {
    /// # Safety
    /// Needs a current GL context.
    pub unsafe fn new(gl: &glow::Context, width: u32, height: u32, format: TargetFormat) -> Result<Self, String> {
        let candidates: &[(u32, u32, u32)] = match format {
            TargetFormat::Rgba8 => &[(glow::RGBA8, glow::RGBA, glow::UNSIGNED_BYTE)],
            TargetFormat::Float => &[
                (glow::RGBA32F, glow::RGBA, glow::FLOAT),
                (glow::RGBA16F, glow::RGBA, glow::HALF_FLOAT),
                (glow::RGBA8, glow::RGBA, glow::UNSIGNED_BYTE),
            ],
        };
        let fbo = gl.create_framebuffer()?;
        for &(internal, fmt, ty) in candidates {
            let raw = gl.create_texture()?;
            gl.bind_texture(glow::TEXTURE_2D, Some(raw));
            set_params(gl, Filter::Nearest);
            gl.tex_image_2d(
                glow::TEXTURE_2D,
                0,
                internal as i32,
                width as i32,
                height as i32,
                0,
                fmt,
                ty,
                glow::PixelUnpackData::Slice(None),
            );
            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(fbo));
            gl.framebuffer_texture_2d(glow::FRAMEBUFFER, glow::COLOR_ATTACHMENT0, glow::TEXTURE_2D, Some(raw), 0);
            if gl.check_framebuffer_status(glow::FRAMEBUFFER) == glow::FRAMEBUFFER_COMPLETE {
                let t = Self { tex: Texture { raw, width, height, filter: Filter::Nearest }, fbo };
                t.clear(gl, [0.0, 0.0, 0.0, 1.0]);
                return Ok(t);
            }
            gl.delete_texture(raw);
        }
        gl.delete_framebuffer(fbo);
        Err(format!("no renderable format for a {width}x{height} {format:?} target"))
    }

    /// Binds the framebuffer and sets the viewport to the whole target.
    pub fn bind(&self, gl: &glow::Context) {
        unsafe {
            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(self.fbo));
            gl.viewport(0, 0, self.tex.width as i32, self.tex.height as i32);
        }
    }

    pub fn clear(&self, gl: &glow::Context, rgba: [f32; 4]) {
        self.bind(gl);
        unsafe {
            gl.clear_color(rgba[0], rgba[1], rgba[2], rgba[3]);
            gl.clear(glow::COLOR_BUFFER_BIT);
        }
    }

    /// Reads the whole target as RGBA8 into `buf` (resized to fit), bottom row first.
    pub fn read_rgba(&self, gl: &glow::Context, buf: &mut Vec<u8>) {
        let (w, h) = (self.tex.width, self.tex.height);
        buf.resize((w * h * 4) as usize, 0);
        unsafe {
            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(self.fbo));
            gl.pixel_store_i32(glow::PACK_ALIGNMENT, 1);
            gl.read_pixels(
                0,
                0,
                w as i32,
                h as i32,
                glow::RGBA,
                glow::UNSIGNED_BYTE,
                glow::PixelPackData::Slice(Some(buf.as_mut_slice())),
            );
            gl.bind_framebuffer(glow::FRAMEBUFFER, None);
        }
    }

    /// Copies this target's pixels into `dst` (same size), like moderngl's `copy_framebuffer`.
    pub fn copy_to(&self, gl: &glow::Context, dst: &Target) {
        unsafe {
            gl.bind_framebuffer(glow::READ_FRAMEBUFFER, Some(self.fbo));
            gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, Some(dst.fbo));
            let (w, h) = (self.tex.width as i32, self.tex.height as i32);
            gl.blit_framebuffer(0, 0, w, h, 0, 0, w, h, glow::COLOR_BUFFER_BIT, glow::NEAREST);
            gl.bind_framebuffer(glow::FRAMEBUFFER, None);
        }
    }

    pub fn destroy(&self, gl: &glow::Context) {
        unsafe { gl.delete_framebuffer(self.fbo) };
        self.tex.destroy(gl);
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;

    #[test]
    fn a_texture_is_reused_only_for_the_same_size_and_sampling() {
        let raw = glow::NativeTexture(std::num::NonZeroU32::MIN);
        let still = Texture { raw, width: 64, height: 48, filter: Filter::Linear };
        assert!(still.fits(64, 48, Filter::Linear));
        assert!(!still.fits(64, 48, Filter::Nearest), "a video of the same size");
        assert!(!still.fits(48, 64, Filter::Linear));
    }
}
