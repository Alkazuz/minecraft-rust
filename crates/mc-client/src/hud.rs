//! Minimal 2D HUD built from the vanilla font sheet and coloured quads.
//!
//! Text is drawn with the same 8x8 glyph grid the Java client uses, so the F3
//! overlay, chat lines and the debug strings look familiar without shipping any
//! font of our own (the sheet is read from the player's installation).

use mc_proto::packet::Slot;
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

/// Width in pixels of `text` at `scale`, from the loaded font's own metrics.
pub fn text_width(renderer: &Renderer, text: &str, scale: f32) -> f32 {
    renderer.text_width(text, scale)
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
    let mut pen_x = x;

    for ch in text.chars() {
        // Glyphs are addressed by character code; codes past the BMP of the
        // sheet simply advance without drawing.
        let glyph = renderer.font().and_then(|font| font.glyph(ch as u32)).copied();
        match glyph {
            Some(glyph) => {
                let width = (glyph.u1 - glyph.u0) * renderer.hud_size().0 as f32;
                let height = (glyph.v1 - glyph.v0) * renderer.hud_size().1 as f32;
                if ch != ' ' {
                    renderer.push_hud_quad(
                        pen_x,
                        y,
                        width * scale,
                        height * scale,
                        [glyph.u0, glyph.v0, glyph.u1, glyph.v1],
                        color,
                    );
                }
                pen_x += glyph.advance * scale;
            }
            None => pen_x += GLYPH_PX * scale,
        }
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
    pub world_time: i64,
    pub sun: f32,
    pub gamma: f32,
    /// False when the server froze the daylight cycle.
    pub daylight_cycle: bool,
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
        format!(
            "Time {} ({}) (sun {:.2}, gamma {:.1})   {} @ {}",
            stats.world_time.rem_euclid(24000),
            if stats.daylight_cycle { "cycle" } else { "frozen" },
            stats.sun,
            stats.gamma,
            stats.username,
            stats.server
        ),
    ];

    let padding = 4.0;
    let width = lines
        .iter()
        .map(|l| renderer.text_width(l, scale))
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

/// Interface scale, following vanilla's automatic GUI scale.
pub fn gui_scale(width: u32, height: u32) -> f32 {
    ((width as f32 / 320.0).min(height as f32 / 240.0)).floor().clamp(1.0, 4.0)
}

/// Draws a block as the isometric cube the vanilla interface uses: a rhombus
/// for the top and two parallelograms for the visible sides, each shaded
/// slightly differently so the block reads as solid.
fn draw_block_cube(renderer: &mut Renderer, top: [f32; 4], side: [f32; 4], x: f32, y: f32, size: f32) {
    let p = |fx: f32, fy: f32| [x + fx * size, y + fy * size];
    let uv = |r: [f32; 4], u: f32, v: f32| [r[0] + (r[2] - r[0]) * u, r[1] + (r[3] - r[1]) * v];

    // Top face: back, right, front, left of the rhombus.
    let top_color = [255, 255, 255, 255];
    renderer.push_hud_quad_corners(
        mc_render::HudTexture::Block,
        [p(0.5, 0.0), p(1.0, 0.25), p(0.5, 0.5), p(0.0, 0.25)],
        [uv(top, 0.0, 0.0), uv(top, 1.0, 0.0), uv(top, 1.0, 1.0), uv(top, 0.0, 1.0)],
        top_color,
    );
    // Left face.
    renderer.push_hud_quad_corners(
        mc_render::HudTexture::Block,
        [p(0.0, 0.25), p(0.5, 0.5), p(0.5, 1.0), p(0.0, 0.75)],
        [uv(side, 0.0, 0.0), uv(side, 1.0, 0.0), uv(side, 1.0, 1.0), uv(side, 0.0, 1.0)],
        [204, 204, 204, 255],
    );
    // Right face.
    renderer.push_hud_quad_corners(
        mc_render::HudTexture::Block,
        [p(0.5, 0.5), p(1.0, 0.25), p(1.0, 0.75), p(0.5, 1.0)],
        [uv(side, 0.0, 0.0), uv(side, 1.0, 0.0), uv(side, 1.0, 1.0), uv(side, 0.0, 1.0)],
        [153, 153, 153, 255],
    );
}

/// Draws the local player's head as a small cube, for the inventory preview.
fn draw_player_head(renderer: &mut Renderer, game: &crate::Game, x: f32, y: f32, size: f32) {
    let Some([front, top, side]) = game.player_head_faces() else { return };
    let p = |fx: f32, fy: f32| [x + fx * size, y + fy * size];
    let uv = |r: [f32; 4], u: f32, v: f32| [r[0] + (r[2] - r[0]) * u, r[1] + (r[3] - r[1]) * v];

    // Front face of the head fills the lower half of the cube.
    renderer.push_hud_quad_corners(
        mc_render::HudTexture::Entity,
        [p(0.0, 0.5), p(1.0, 0.5), p(1.0, 1.0), p(0.0, 1.0)],
        [uv(front, 0.0, 0.0), uv(front, 1.0, 0.0), uv(front, 1.0, 1.0), uv(front, 0.0, 1.0)],
        [255, 255, 255, 255],
    );
    renderer.push_hud_quad_corners(
        mc_render::HudTexture::Entity,
        [p(0.0, 0.0), p(1.0, 0.0), p(1.0, 0.5), p(0.0, 0.5)],
        [uv(top, 0.0, 1.0), uv(top, 1.0, 1.0), uv(top, 1.0, 0.0), uv(top, 0.0, 0.0)],
        [200, 200, 200, 255],
    );
    let _ = side;
}

/// Draws one item stack icon (block or item) inside a `size` box.
fn draw_item(renderer: &mut Renderer, game: &crate::Game, item: &Slot, x: f32, y: f32, size: f32) {
    if item.is_empty() {
        return;
    }
    if item.item_id < 256 {
        if game.block_is_cube(item.item_id) {
            if let Some((top, side)) = game.block_face_uvs(item.item_id, item.damage) {
                draw_block_cube(renderer, top, side, x, y, size);
                return;
            }
        }
        if let Some(uv) = game.block_icon_uv(item.item_id, item.damage) {
            renderer.push_hud_block_quad(x, y, size, size, uv, [255, 255, 255, 255]);
            return;
        }
    }
    if let Some(uv) = game.item_icon_uv(item.item_id, item.damage) {
        renderer.push_hud_item_quad(x, y, size, size, uv, [255, 255, 255, 255]);
    }
}

/// Draws the stack count in the bottom-right corner of a slot.
fn draw_count(renderer: &mut Renderer, item: &Slot, x: f32, y: f32, size: f32, scale: f32) {
    if item.is_empty() || item.count <= 1 {
        return;
    }
    let text = item.count.to_string();
    let width = renderer.text_width(&text, scale);
    draw_text_shadowed(
        renderer,
        &text,
        x + size - width,
        y + size - 7.0 * scale,
        scale,
        [255, 255, 255, 255],
    );
}

/// Hotbar: nine slots from the vanilla widgets sheet, with item icons and
/// stack counts.
pub fn draw_hotbar(renderer: &mut Renderer, game: &crate::Game, width: u32, height: u32) {
    let scale = gui_scale(width, height);
    let unit = 20.0 * scale;
    let total = 182.0 * scale;
    let x0 = ((width as f32 - total) * 0.5).floor();
    let y0 = (height as f32 - 22.0 * scale).floor();

    if let Some(uv) = game.gui_atlas.sub_rect("widgets", 0, 0, 182, 22) {
        renderer.push_hud_gui_quad(x0, y0, total, 22.0 * scale, uv, [255, 255, 255, 255]);
    }

    for index in 0..9usize {
        let x = x0 + (1.0 + index as f32 * 20.0) * scale;
        let y = y0 + scale;
        if let Some(item) = game.inventory.get(36 + index) {
            draw_item(renderer, game, item, x, y, 16.0 * scale);
            draw_count(renderer, item, x, y, 16.0 * scale, scale);
        }
    }

    // Selection frame last, so it sits on top of the icons.
    if let Some(uv) = game.gui_atlas.sub_rect("widgets", 0, 22, 24, 24) {
        let x = x0 + (game.held_slot.clamp(0, 8) as f32 * 20.0 - 1.0) * scale;
        renderer.push_hud_gui_quad(x, y0 - scale, 24.0 * scale, 24.0 * scale, uv, [255, 255, 255, 255]);
    }
    let _ = unit;
}

/// Draws the open container window (inventory, chest, crafting table...).
///
/// `mouse` is the cursor in screen pixels; the hovered slot is highlighted and
/// the cursor stack is drawn under the pointer.
pub fn draw_container(
    renderer: &mut Renderer,
    game: &crate::Game,
    width: u32,
    height: u32,
    mouse: Option<(f32, f32)>,
    theme: &HudTheme,
) {
    let Some(window) = game.window.as_ref() else { return };
    let scale = gui_scale(width, height);
    let layout = window.layout();
    let gui_w = layout.width * scale;
    let gui_h = layout.height * scale;
    let x0 = ((width as f32 - gui_w) * 0.5).floor();
    let y0 = ((height as f32 - gui_h) * 0.5).floor();

    // Background: darken the world, then the container sheet. Both go in the
    // GUI batch so icons and text stay on top of them.
    renderer.push_hud_rect_tex(
        mc_render::HudTexture::Gui,
        0.0,
        0.0,
        width as f32,
        height as f32,
        [0, 0, 0, 160],
    );

    let (sheet, sheet_h) = window.kind.background();
    if let crate::container::ContainerKind::Chest { rows } = window.kind {
        // Chests use the 6-row sheet cut into a top and a bottom half.
        let top_h = rows as u32 * 18 + 17;
        if let Some(uv) = game.gui_atlas.sub_rect(sheet, 0, 0, 176, top_h) {
            renderer.push_hud_gui_quad(x0, y0, 176.0 * scale, top_h as f32 * scale, uv, [255; 4]);
        }
        let bottom_y = y0 + top_h as f32 * scale;
        let bottom_h = 222 - 126;
        if let Some(uv) = game.gui_atlas.sub_rect(sheet, 0, 126, 176, bottom_h) {
            renderer.push_hud_gui_quad(
                x0,
                bottom_y,
                176.0 * scale,
                bottom_h as f32 * scale,
                uv,
                [255; 4],
            );
        }
    } else if let Some(uv) = game.gui_atlas.sub_rect(sheet, 0, 0, 176, sheet_h) {
        renderer.push_hud_gui_quad(x0, y0, 176.0 * scale, sheet_h as f32 * scale, uv, [255; 4]);
    }

    // Player preview: vanilla draws the whole model there, we draw the head.
    if window.kind == crate::container::ContainerKind::Player {
        draw_player_head(renderer, game, x0 + 38.0 * scale, y0 + 14.0 * scale, 28.0 * scale);
    }

    // Title.
    draw_text_shadowed(
        renderer,
        &window.title,
        x0 + 8.0 * scale,
        y0 + 6.0 * scale,
        scale,
        [64, 64, 64, 255],
    );

    // Slots: hover highlight, then the stack.
    let mut hovered = None;
    for &(index, sx, sy) in &layout.slots {
        let px = x0 + sx * scale;
        let py = y0 + sy * scale;
        let size = 16.0 * scale;

        if let Some((mx, my)) = mouse {
            if mx >= px && mx < px + size && my >= py && my < py + size {
                hovered = Some(index);
            }
        }
        if let Some(item) = window.slots.get(index) {
            draw_item(renderer, game, item, px, py, size);
            draw_count(renderer, item, px, py, size, scale);
        }
    }

    if let Some(index) = hovered {
        if let Some(&(_, sx, sy)) = layout.slots.iter().find(|(i, _, _)| *i == index) {
            renderer.push_hud_rect_tex(
                mc_render::HudTexture::Gui,
                x0 + sx * scale - scale,
                y0 + sy * scale - scale,
                18.0 * scale,
                18.0 * scale,
                [255, 255, 255, 90],
            );
        }
    }

    // The stack carried by the cursor.
    if !window.cursor.is_empty() {
        if let Some((mx, my)) = mouse {
            draw_item(renderer, game, &window.cursor, mx - 8.0 * scale, my - 8.0 * scale, 16.0 * scale);
            draw_count(renderer, &window.cursor, mx - 8.0 * scale, my - 8.0 * scale, 16.0 * scale, scale);
        }
    }

    let _ = theme;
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

/// Slot index under the cursor, if the pointer is over one.
pub fn slot_under_mouse(
    game: &crate::Game,
    width: u32,
    height: u32,
    mouse: (f32, f32),
) -> Option<usize> {
    let window = game.window.as_ref()?;
    let scale = gui_scale(width, height);
    let layout = window.layout();
    let x0 = ((width as f32 - layout.width * scale) * 0.5).floor();
    let y0 = ((height as f32 - layout.height * scale) * 0.5).floor();
    let size = 16.0 * scale;
    for &(index, sx, sy) in &layout.slots {
        let px = x0 + sx * scale;
        let py = y0 + sy * scale;
        if mouse.0 >= px && mouse.0 < px + size && mouse.1 >= py && mouse.1 < py + size {
            return Some(index);
        }
    }
    None
}

/// Health, armour, hunger, experience and breath, in the vanilla layout above
/// the hotbar.
pub fn draw_player_stats(renderer: &mut Renderer, game: &crate::Game, width: u32, height: u32) {
    let scale = gui_scale(width, height);
    let center = width as f32 * 0.5;
    let left = center - 91.0 * scale;
    let right = center + 91.0 * scale;
    let hotbar_top = height as f32 - 22.0 * scale;

    let icon = |renderer: &mut Renderer, x: f32, y: f32, sx: u32, sy: u32| {
        if let Some(uv) = game.gui_atlas.sub_rect("icons", sx, sy, 9, 9) {
            renderer.push_hud_gui_quad(x, y, 9.0 * scale, 9.0 * scale, uv, [255; 4]);
        }
    };

    // Health: ten hearts, full or half.
    let health = game.player.health.max(0.0);
    let hearts_y = hotbar_top - 17.0 * scale;
    for i in 0..10 {
        let x = left + i as f32 * 8.0 * scale;
        icon(renderer, x, hearts_y, 16, 0);
        let value = health - (i as f32) * 2.0;
        if value >= 1.0 {
            icon(renderer, x, hearts_y, 52, 0);
        } else if value >= 0.5 {
            icon(renderer, x, hearts_y, 61, 0);
        }
    }

    // Armour, when wearing any.
    let armor = game.armor_points();
    if armor > 0 {
        let armor_y = hearts_y - 10.0 * scale;
        for i in 0..10 {
            let x = left + i as f32 * 8.0 * scale;
            icon(renderer, x, armor_y, 16, 9);
            let value = armor - i * 2;
            if value >= 2 {
                icon(renderer, x, armor_y, 34, 9);
            } else if value == 1 {
                icon(renderer, x, armor_y, 25, 9);
            }
        }
    }

    // Hunger, right aligned.
    let food = game.player.food.clamp(0, 20);
    for i in 0..10 {
        let x = right - 9.0 * scale - i as f32 * 8.0 * scale;
        icon(renderer, x, hearts_y, 16, 27);
        let value = food - i * 2;
        if value >= 2 {
            icon(renderer, x, hearts_y, 52, 27);
        } else if value == 1 {
            icon(renderer, x, hearts_y, 61, 27);
        }
    }

    // Experience bar.
    let bar_y = hotbar_top - 7.0 * scale;
    if let Some(uv) = game.gui_atlas.sub_rect("icons", 0, 64, 182, 5) {
        renderer.push_hud_gui_quad(left, bar_y, 182.0 * scale, 5.0 * scale, uv, [255; 4]);
    }
    let filled = (182.0 * game.xp_bar.clamp(0.0, 1.0)).max(0.0);
    if filled > 0.0 {
        if let Some(uv) = game.gui_atlas.sub_rect("icons", 0, 69, filled.ceil() as u32, 5) {
            renderer.push_hud_gui_quad(left, bar_y, filled * scale, 5.0 * scale, uv, [255; 4]);
        }
    }
    if game.xp_level > 0 {
        let text = game.xp_level.to_string();
        let text_width = renderer.text_width(&text, scale);
        draw_text_shadowed(
            renderer,
            &text,
            center - text_width * 0.5,
            hotbar_top - 15.0 * scale,
            scale,
            [128, 255, 32, 255],
        );
    }
}
