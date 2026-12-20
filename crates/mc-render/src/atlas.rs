//! Texture atlas.
//!
//! Every block texture referenced by the registry is packed into one RGBA
//! texture so the world can be drawn in a single bind group. Textures behind a
//! resource pack can be any resolution; they are normalised into square cells.
//! Java animated textures (vertical frame strips) keep their frames and are
//! re-uploaded in place, so packs animating water/lava/portal work.

use std::collections::HashMap;

use mc_world::block;

use crate::assets::{Assets, Image};

#[derive(Debug, Clone, Copy, Default)]
pub struct Rect {
    /// Texture coordinates with a half-texel inset to stop bleeding.
    pub u0: f32,
    pub v0: f32,
    pub u1: f32,
    pub v1: f32,
    /// Pixel rect inside the atlas.
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
}

#[derive(Clone)]
pub struct AnimatedTexture {
    pub rect: Rect,
    pub frames: Vec<Vec<u8>>,
    pub frame_time_ms: f32,
    /// Current frame index for the clock, tracked by the renderer.
    pub current: u32,
}

#[derive(Clone)]
pub struct Atlas {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
    pub cell: u32,
    /// `(id << 4 | meta) -> [top, bottom, side]` UV rects.
    pub face_rects: Vec<[Rect; 3]>,
    /// Grass/foliage side overlay per block id.
    pub overlays: Vec<Option<Rect>>,
    pub animated: Vec<AnimatedTexture>,
}

impl Atlas {
    #[inline]
    pub fn rects_for(&self, state: u16) -> &[Rect; 3] {
        &self.face_rects[(state & 0xFFF) as usize]
    }

    /// Updates animated textures for the given elapsed time; returns the pixel
    /// rects that changed and need re-uploading.
    pub fn advance_animations(&mut self, elapsed_ms: f32) -> Vec<Rect> {
        let mut changed = Vec::new();
        for anim in &mut self.animated {
            let frame = ((elapsed_ms / anim.frame_time_ms) as u32) % anim.frames.len().max(1) as u32;
            if frame != anim.current {
                anim.current = frame;
                changed.push(anim.rect);
            }
        }
        changed
    }

    /// Raw pixels for the current frame of an animated texture.
    pub fn animated_pixels(&self, index: usize) -> &[u8] {
        let anim = &self.animated[index];
        &anim.frames[anim.current as usize]
    }
}

/// Builds the atlas from the asset store plus a list of extra texture names.
pub fn build(assets: &Assets, extra: &[&str]) -> Atlas {
    let mut names: Vec<&'static str> = Vec::new();
    let mut seen: HashMap<&'static str, ()> = HashMap::new();

    for id in 0u16..256 {
        let def = block::def(id);
        for variant in def.variants {
            for name in [variant.top, variant.bottom, variant.side] {
                if seen.insert(name, ()).is_none() {
                    names.push(name);
                }
            }
        }
        if let Some(overlay) = def.side_overlay {
            if seen.insert(overlay, ()).is_none() {
                names.push(overlay);
            }
        }
    }
    // The block that unknown ids fall back to is already registered.

    for name in extra {
        // `extra` entries are short names resolved through the same loader.
        if !names.contains(name) {
            names.push(Box::leak(name.to_string().into_boxed_str()));
        }
    }

    // Load every image once; missing textures become the checkerboard.
    let mut images: Vec<(&'static str, Image)> = Vec::with_capacity(names.len());
    for name in &names {
        let image = assets.texture(name).unwrap_or_else(missing_texture);
        images.push((name, image));
    }

    let cell = images
        .iter()
        .map(|(_, img)| img.width.max(1))
        .max()
        .unwrap_or(16)
        .clamp(16, 128);

    let columns = (images.len() as f32).sqrt().ceil() as u32;
    let columns = columns.max(1).next_power_of_two();
    let rows = (images.len() as u32).div_ceil(columns).max(1);
    let width = (columns * cell).next_power_of_two();
    let height = (rows * cell).next_power_of_two();

    let mut pixels = vec![0u8; (width * height * 4) as usize];
    let mut rects: HashMap<&'static str, Rect> = HashMap::new();
    let mut animated: Vec<AnimatedTexture> = Vec::new();

    for (index, (name, image)) in images.iter().enumerate() {
        let col = index as u32 % columns;
        let row = index as u32 / columns;
        let x = col * cell;
        let y = row * cell;

        let frames = image.frame_count();
        let frame_pixels = blit_frame(&mut pixels, width, x, y, cell, image, 0);
        let _ = frame_pixels;

        let inset = 0.5 / width as f32;
        let rect = Rect {
            u0: x as f32 / width as f32 + inset,
            v0: y as f32 / height as f32 + inset,
            u1: (x + cell) as f32 / width as f32 - inset,
            v1: (y + cell) as f32 / height as f32 - inset,
            x,
            y,
            w: cell,
            h: cell,
        };
        rects.insert(name, rect);

        if frames > 1 {
            let mut all = Vec::with_capacity(frames as usize);
            for f in 0..frames {
                let mut frame_buf = vec![0u8; (cell * cell * 4) as usize];
                let src = image.frame(f);
                scale_into(src, image.width, image.width, &mut frame_buf, cell);
                all.push(frame_buf);
            }
            animated.push(AnimatedTexture {
                rect,
                frames: all,
                frame_time_ms: 50.0,
                current: 0,
            });
        }
    }

    let mut face_rects = vec![[Rect::default(); 3]; 4096];
    let mut overlays = vec![None; 256];
    for id in 0u16..256 {
        let def = block::def(id);
        for meta in 0u16..16 {
            let variant = def.variant(meta as u8);
            let top = rects.get(variant.top).copied().unwrap_or_default();
            let bottom = rects.get(variant.bottom).copied().unwrap_or_default();
            let side = rects.get(variant.side).copied().unwrap_or_default();
            face_rects[((id << 4) | meta) as usize] = [top, bottom, side];
        }
        overlays[id as usize] = def.side_overlay.and_then(|o| rects.get(o).copied());
    }

    Atlas { width, height, pixels, cell, face_rects, overlays, animated }
}

/// Copies one frame into the atlas, scaling with nearest-neighbour when a pack
/// uses a different resolution than the atlas cell.
fn blit_frame(dst: &mut [u8], dst_width: u32, x: u32, y: u32, cell: u32, image: &Image, frame: u32) {
    let src = image.frame(frame);
    let src_size = image.width;
    for dy in 0..cell {
        let sy = dy * src_size / cell;
        for dx in 0..cell {
            let sx = dx * src_size / cell;
            let si = ((sy * src_size + sx) * 4) as usize;
            let di = (((y + dy) * dst_width + (x + dx)) * 4) as usize;
            if si + 3 < src.len() && di + 3 < dst.len() {
                dst[di..di + 4].copy_from_slice(&src[si..si + 4]);
            }
        }
    }
}

fn scale_into(src: &[u8], src_width: u32, _src_height: u32, dst: &mut [u8], cell: u32) {
    for dy in 0..cell {
        let sy = dy * src_width / cell;
        for dx in 0..cell {
            let sx = dx * src_width / cell;
            let si = ((sy * src_width + sx) * 4) as usize;
            let di = ((dy * cell + dx) * 4) as usize;
            if si + 3 < src.len() && di + 3 < dst.len() {
                dst[di..di + 4].copy_from_slice(&src[si..si + 4]);
            }
        }
    }
}

/// The classic magenta/black "missing texture" checker.
pub fn missing_texture() -> Image {
    let size = 16u32;
    let mut pixels = vec![0u8; (size * size * 4) as usize];
    for y in 0..size {
        for x in 0..size {
            let magenta = ((x / 8) + (y / 8)) % 2 == 0;
            let i = ((y * size + x) * 4) as usize;
            let (r, g, b) = if magenta { (248, 0, 248) } else { (0, 0, 0) };
            pixels[i..i + 4].copy_from_slice(&[r, g, b, 255]);
        }
    }
    Image { width: size, height: size, pixels }
}
