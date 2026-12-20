//! Minimal 2D HUD built from the vanilla font sheet and coloured quads.
//!
//! Text is drawn with the same 8x8 glyph grid the Java client uses, so the F3
//! overlay, chat lines and the debug strings look familiar without shipping any
//! font of our own (the sheet is read from the player's installation).

use mc_render::Renderer;

/// Glyph cell size in the font sheet, in pixels.
pub const GLYPH_PX: f32 = 8.0;

#[derive(Debug, Clone, Copy)]
pub struct HudTheme {
    pub text_scale: f32,
    pub debug_bg: [u8; 4],
    pub text_color: [u8; 4],
}

impl Default for HudTheme {
    fn default() -> Self {
        Self {
            text_scale: 2.0,
            debug_bg: [0, 0, 0, 140],
            text_color: [255, 255, 255, 255],
        }
    }
}

/// Width in pixels of `text` at `scale`.
pub fn text_width(text: &str, scale: f32) -> f32 {
    text.chars().count() as f32 * GLYPH_PX * scale
}

/// Draws text at screen pixel coordinates. Returns the advance width.
pub fn draw_text(
    renderer: &mut Renderer,
    text: &str,
    x: f32,
    y: f32,
    scale: f32,
    color: [u8; 4],
) -> f32 {
    let (font_w, font_h) = renderer.hud_size();
    let font_w = font_w as f32;
    let font_h = font_h as f32;
    let mut pen_x = x;

    for ch in text.chars() {
        if ch != ' ' {
            let index = (ch as u32).wrapping_sub(32);
            if index < 256 {
                let col = (index % 16) as f32;
                let row = (index / 16) as f32;
                let u0 = col * GLYPH_PX / font_w;
                let v0 = row * GLYPH_PX / font_h;
                let u1 = (col + 1.0) * GLYPH_PX / font_w;
                let v1 = (row + 1.0) * GLYPH_PX / font_h;
                renderer.push_hud_quad(pen_x, y, GLYPH_PX * scale, GLYPH_PX * scale, [u0, v0, u1, v1], color);
            }
        }
        pen_x += GLYPH_PX * scale;
    }

    pen_x - x
}

/// Draws a line with a dark shadow, like the vanilla in-game text.
pub fn draw_text_shadowed(
    renderer: &mut Renderer,
    text: &str,
    x: f32,
    y: f32,
    scale: f32,
    color: [u8; 4],
) -> f32 {
    let shadow = [color[0] / 4, color[1] / 4, color[2] / 4, color[3]];
    draw_text(renderer, text, x + scale, y + scale, scale, shadow);
    draw_text(renderer, text, x, y, scale, color)
}

/// Debug overlay: FPS, position, chunk counts, memory.
pub struct DebugStats {
    pub fps: u32,
    pub frame_ms: f32,
    pub x: f64,
    pub y: f64,
    pub z: f64,
    pub yaw: f32,
    pub pitch: f32,
    pub chunks: usize,
    pub sections_drawn: usize,
    pub sections_queued: usize,
    pub gpu_bytes: u64,
    pub chunk_bytes: usize,
    pub rss_mb: f32,
    pub packet_count: u64,
    pub tick: u64,
    pub view_distance: i32,
    pub sprinting: bool,
    pub flying: bool,
    pub on_ground: bool,
    pub server: String,
    pub username: String,
}

pub fn draw_debug(renderer: &mut Renderer, stats: &DebugStats, theme: &HudTheme) {
    let scale = theme.text_scale;
    let line_height = GLYPH_PX * scale + 2.0;

    let lines = [
        format!("RustCraft 1.8.8  {} fps  ({:.2} ms)", stats.fps, stats.frame_ms),
        format!("XYZ: {:.3} / {:.5} / {:.3}", stats.x, stats.y, stats.z),
        format!("Yaw/Pitch: {:.2} / {:.2}", stats.yaw, stats.pitch),
        format!(
            "Chunks: {} loaded  {} sections drawn  {} queued",
            stats.chunks, stats.sections_drawn, stats.sections_queued
        ),
        format!(
            "GPU mesh {:.1} MiB   chunk RAM {:.1} MiB   RSS {:.0} MiB",
            stats.gpu_bytes as f64 / (1024.0 * 1024.0),
            stats.chunk_bytes as f64 / (1024.0 * 1024.0),
            stats.rss_mb
        ),
        format!(
            "Tick {}   view {}   sprint {}   fly {}   ground {}",
            stats.tick, stats.view_distance, stats.sprinting, stats.flying, stats.on_ground
        ),
        format!("{} @ {}", stats.username, stats.server),
    ];

    let padding = 4.0;
    let width = lines
        .iter()
        .map(|l| text_width(l, scale))
        .fold(0.0f32, f32::max)
        + padding * 2.0;
    let height = lines.len() as f32 * line_height + padding * 2.0;

    renderer.push_hud_rect(2.0, 2.0, width, height, theme.debug_bg);

    let mut y = padding + 2.0;
    for line in &lines {
        draw_text_shadowed(renderer, line, padding + 2.0, y, scale, theme.text_color);
        y += line_height;
    }
}

/// Crosshair: two small quads, no texture needed.
pub fn draw_crosshair(renderer: &mut Renderer, width: u32, height: u32) {
    let cx = width as f32 / 2.0;
    let cy = height as f32 / 2.0;
    let color = [255, 255, 255, 200];
    renderer.push_hud_rect(cx - 8.0, cy - 1.0, 16.0, 2.0, color);
    renderer.push_hud_rect(cx - 1.0, cy - 8.0, 2.0, 16.0, color);
}

/// Chat lines in the bottom-left corner, newest last.
pub fn draw_chat(renderer: &mut Renderer, lines: &[String], height: u32, theme: &HudTheme) {
    let scale = theme.text_scale * 0.9;
    let line_height = GLYPH_PX * scale + 1.0;
    let mut y = height as f32 - 24.0 - lines.len() as f32 * line_height;
    for line in lines.iter().rev().take(10).rev() {
        draw_text_shadowed(renderer, line, 4.0, y, scale, [255, 255, 255, 255]);
        y += line_height;
    }
}

/// Hotbar: nine slots, the selected one framed, block items drawn with their
/// own texture from the block atlas.
pub fn draw_hotbar(renderer: &mut Renderer, game: &crate::Game, width: u32, height: u32) {
    const SLOTS: i32 = 9;
    let scale = 2.0;
    let slot = 20.0 * scale;
    let gap = 2.0;
    let total = SLOTS as f32 * (slot + gap) - gap;
    let x0 = (width as f32 - total) * 0.5;
    let y0 = height as f32 - slot - 8.0;

    for index in 0..SLOTS {
        let x = x0 + index as f32 * (slot + gap);
        let selected = index == game.held_slot as i32;

        renderer.push_hud_rect(x, y0, slot, slot, [0, 0, 0, 120]);
        if selected {
            // Frame around the active slot.
            renderer.push_hud_rect(x - 2.0, y0 - 2.0, slot + 4.0, 2.0, [255, 255, 255, 200]);
            renderer.push_hud_rect(x - 2.0, y0 + slot, slot + 4.0, 2.0, [255, 255, 255, 200]);
            renderer.push_hud_rect(x - 2.0, y0, 2.0, slot, [255, 255, 255, 200]);
            renderer.push_hud_rect(x + slot, y0, 2.0, slot, [255, 255, 255, 200]);
        }

        let item_slot = 36 + index as usize;
        if let Some(item) = game.inventory.get(item_slot) {
            if !item.is_empty() {
                if let Some(uv) = game.block_icon_uv(item.item_id) {
                    renderer.push_hud_block_quad(
                        x + 2.0,
                        y0 + 2.0,
                        slot - 4.0,
                        slot - 4.0,
                        uv,
                        [255, 255, 255, 255],
                    );
                }
            }
        }
    }
}

/// Chat input line at the bottom of the screen.
pub fn draw_chat_input(
    renderer: &mut Renderer,
    input: &str,
    width: u32,
    height: u32,
    theme: &HudTheme,
) {
    let scale = theme.text_scale;
    let y = height as f32 - 14.0 - GLYPH_PX * scale;
    renderer.push_hud_rect(0.0, y - 4.0, width as f32, GLYPH_PX * scale + 8.0, [0, 0, 0, 160]);
    let text = format!("> {input}_");
    draw_text_shadowed(renderer, &text, 4.0, y, scale, [255, 255, 255, 255]);
}
