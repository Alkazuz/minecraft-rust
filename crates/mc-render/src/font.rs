//! The vanilla bitmap font.
//!
//! `assets/minecraft/textures/font/ascii.png` is a 16x16 grid of glyph cells
//! addressed **by character code** (`code % 16`, `code / 16`), not by
//! `code - 32`. Getting that wrong shifts every glyph by two rows, which is
//! exactly what made the first debug overlays unreadable.
//!
//! Glyph advances are proportional: vanilla measures the ink bounds inside each
//! cell when it reads the sheet, so a resource pack that redraws the font keeps
//! correct spacing without any extra data.

use crate::assets::Image;

#[derive(Debug, Clone, Copy, Default)]
pub struct Glyph {
    pub u0: f32,
    pub v0: f32,
    pub u1: f32,
    pub v1: f32,
    /// Horizontal advance in sheet pixels; multiply by the text scale.
    pub advance: f32,
}

pub struct Font {
    glyphs: Box<[Glyph; 256]>,
    /// Cell height in sheet pixels, i.e. the glyph image height.
    pub cell_height: f32,
}

impl Font {
    pub fn build(image: &Image) -> Font {
        let width = image.width.max(1);
        let height = image.height.max(1);
        let cell_w = (width / 16).max(1);
        let cell_h = (height / 16).max(1);

        let mut glyphs = Box::new([Glyph::default(); 256]);

        for code in 0..256u32 {
            let x0 = (code % 16) * cell_w;
            let y0 = (code / 16) * cell_h;

            let mut min_x = cell_w as i32;
            let mut max_x = -1i32;
            for y in y0..(y0 + cell_h).min(height) {
                for x in x0..(x0 + cell_w).min(width) {
                    let alpha = image.pixels[((y * width + x) * 4 + 3) as usize];
                    if alpha > 8 {
                        min_x = min_x.min((x - x0) as i32);
                        max_x = max_x.max((x - x0) as i32);
                    }
                }
            }

            let (u0, u1, advance) = if max_x < min_x {
                // Blank cell: the space, and control codes the sheet leaves out.
                (
                    x0 as f32 / width as f32,
                    (x0 + cell_w) as f32 / width as f32,
                    cell_w as f32 * 0.5,
                )
            } else {
                (
                    (x0 + min_x as u32) as f32 / width as f32,
                    (x0 + max_x as u32 + 1) as f32 / width as f32,
                    // Ink width plus the one-pixel gap between characters.
                    (max_x - min_x + 2) as f32,
                )
            };

            glyphs[code as usize] = Glyph {
                u0,
                v0: y0 as f32 / height as f32,
                u1,
                v1: (y0 + cell_h) as f32 / height as f32,
                advance,
            };
        }

        Font { glyphs, cell_height: cell_h as f32 }
    }

    #[inline]
    pub fn glyph(&self, code: u32) -> Option<&Glyph> {
        self.glyphs.get(code as usize)
    }

    /// Width of `text` at `scale`, in screen pixels.
    pub fn text_width(&self, text: &str, scale: f32) -> f32 {
        text.chars()
            .map(|ch| self.glyph(ch as u32).map(|g| g.advance).unwrap_or(8.0))
            .sum::<f32>()
            * scale
    }
}
