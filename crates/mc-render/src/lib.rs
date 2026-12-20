//! Rendering: asset/resource-pack loading, texture atlas, chunk meshing and
//! the wgpu draw path.

pub mod assets;
pub mod atlas;
pub mod camera;
pub mod color;
pub mod font;
pub mod mesher;
pub mod renderer;

pub use assets::{Assets, Image};
pub use atlas::{Atlas, GuiAtlas, ItemAtlas};
pub use camera::Camera;
pub use color::Colorizer;
pub use font::{Font, Glyph};
pub use mesher::{mesh_section, SectionMesh, Vertex};
pub use renderer::{HudTexture, HudVertex, Renderer, Sky, Textures};

/// Converts one sRGB-encoded colour channel to linear space.
///
/// The Java client works in gamma space (fixed-function blending, no sRGB
/// framebuffer), so a face lit at 50% is simply `texel * 0.5`. Our targets and
/// textures are sRGB, so the same product has to be computed linearly or the
/// whole world comes out washed out — grey grass instead of green.
#[inline]
pub fn srgb_to_linear(c: f32) -> f32 {
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}
