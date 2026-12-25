//! ditherGL render pipeline on `glow`: one code path for desktop OpenGL 3.3 and WebGL2/GLES 3.0.

pub mod gl;
pub mod renderer;
pub mod shaders;

pub use gl::Filter;
pub use renderer::{Frame, Renderer, Viewport, QUOTE_HEIGHT};

pub use glow;
