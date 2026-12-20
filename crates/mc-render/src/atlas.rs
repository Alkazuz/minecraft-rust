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
    /// UV rectangle of the plain white cell.
    pub white_rect: Rect,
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

    // A pure white cell lets untextured geometry (selection outlines, dark
    // overlays) share the world pipeline and bind group.
    let white = {
        let mut pixels = vec![255u8; 16 * 16 * 4];
        for chunk in pixels.chunks_mut(4) {
            chunk[3] = 255;
        }
        Image { width: 16, height: 16, pixels }
    };

    // Load every image once; missing textures become the checkerboard.
    let mut images: Vec<(&'static str, Image)> = Vec::with_capacity(names.len() + 1);
    images.push(("__white", white));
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

    let white_rect = rects.get("__white").copied().unwrap_or_default();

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

    Atlas { width, height, pixels, cell, face_rects, overlays, animated, white_rect }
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

/// Atlas of entity textures (player skins and mobs), separate from the block
/// atlas because entity models address their texture in pixels.
pub struct EntityAtlas {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
    /// name -> (rectangle in the atlas, source texture width/height)
    pub rects: HashMap<&'static str, (Rect, u32, u32)>,
}

/// Entity textures the models can use, mapped to their resource paths.
pub const ENTITY_TEXTURES: &[(&str, &str)] = &[
    ("steve", "minecraft/textures/entity/steve.png"),
    ("alex", "minecraft/textures/entity/alex.png"),
    ("zombie", "minecraft/textures/entity/zombie/zombie.png"),
    ("zombie_pigman", "minecraft/textures/entity/zombie_pigman.png"),
    ("skeleton", "minecraft/textures/entity/skeleton/skeleton.png"),
    ("creeper", "minecraft/textures/entity/creeper/creeper.png"),
    ("spider", "minecraft/textures/entity/spider/spider.png"),
    ("cave_spider", "minecraft/textures/entity/spider/cave_spider.png"),
    ("enderman", "minecraft/textures/entity/enderman/enderman.png"),
    ("endermite", "minecraft/textures/entity/endermite.png"),
    ("silverfish", "minecraft/textures/entity/silverfish.png"),
    ("blaze", "minecraft/textures/entity/blaze.png"),
    ("ghast", "minecraft/textures/entity/ghast/ghast.png"),
    ("magma_cube", "minecraft/textures/entity/slime/magmacube.png"),
    ("slime", "minecraft/textures/entity/slime/slime.png"),
    ("iron_golem", "minecraft/textures/entity/iron_golem.png"),
    ("snowman", "minecraft/textures/entity/snowman.png"),
    ("witch", "minecraft/textures/entity/witch.png"),
    ("wither", "minecraft/textures/entity/wither/wither.png"),
    ("guardian", "minecraft/textures/entity/guardian.png"),
    ("bat", "minecraft/textures/entity/bat.png"),
    ("squid", "minecraft/textures/entity/squid.png"),
    ("pig", "minecraft/textures/entity/pig/pig.png"),
    ("sheep", "minecraft/textures/entity/sheep/sheep.png"),
    ("cow", "minecraft/textures/entity/cow/cow.png"),
    ("mooshroom", "minecraft/textures/entity/cow/mooshroom.png"),
    ("chicken", "minecraft/textures/entity/chicken.png"),
    ("wolf", "minecraft/textures/entity/wolf/wolf.png"),
    ("ocelot", "minecraft/textures/entity/cat/ocelot.png"),
    ("horse", "minecraft/textures/entity/horse/horse_brown.png"),
    ("rabbit", "minecraft/textures/entity/rabbit/brown.png"),
    ("villager", "minecraft/textures/entity/villager/farmer.png"),
];

pub fn build_entity_atlas(assets: &Assets) -> EntityAtlas {
    let mut loaded: Vec<(&'static str, Image)> = Vec::new();
    for (name, path) in ENTITY_TEXTURES {
        let image = assets
            .read(path)
            .and_then(|bytes| crate::assets::decode_png_public(&bytes).ok())
            .unwrap_or_else(missing_texture);
        // Normalise the name lifetime for the map key.
        let name: &'static str = Box::leak(name.to_string().into_boxed_str());
        loaded.push((name, image));
    }

    let cell = loaded.iter().map(|(_, img)| img.width.max(img.height)).max().unwrap_or(64).max(16);
    let columns = (loaded.len() as f32).sqrt().ceil() as u32;
    let columns = columns.max(1).next_power_of_two();
    let rows = (loaded.len() as u32).div_ceil(columns).max(1);
    let width = (columns * cell).next_power_of_two();
    let height = (rows * cell).next_power_of_two();

    let mut pixels = vec![0u8; (width * height * 4) as usize];
    let mut rects = HashMap::new();

    for (index, (name, image)) in loaded.iter().enumerate() {
        let col = index as u32 % columns;
        let row = index as u32 / columns;
        let x = col * cell;
        let y = row * cell;

        // Entity models address their texture by pixel, so fit the source into
        // the cell while keeping its aspect ratio.
        for dy in 0..cell {
            let sy = dy * image.height / cell;
            for dx in 0..cell {
                let sx = dx * image.width / cell;
                let si = ((sy * image.width + sx) * 4) as usize;
                let di = (((y + dy) * width + (x + dx)) * 4) as usize;
                if si + 3 < image.pixels.len() && di + 3 < pixels.len() {
                    pixels[di..di + 4].copy_from_slice(&image.pixels[si..si + 4]);
                }
            }
        }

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
        // The model addresses its texture in *source* pixels, so remember the
        // real size: the cell may be larger (the atlas is as big as the largest
        // texture).
        rects.insert(*name, (rect, image.width, image.height));
    }

    EntityAtlas { width, height, pixels, rects }
}

// ---------------------------------------------------------------------------
// GUI sheets (container backgrounds) and item sprites
// ---------------------------------------------------------------------------

/// Container background sheets, packed into one texture so the whole GUI can be
/// drawn with a single bind group.
pub struct GuiAtlas {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
    /// name -> pixel rectangle in the atlas.
    pub rects: HashMap<&'static str, Rect>,
}

/// `(atlas name, resource path)` of the sheets the interface draws from.
pub const GUI_SHEETS: &[(&str, &str)] = &[
    ("inventory", "minecraft/textures/gui/container/inventory.png"),
    ("generic_54", "minecraft/textures/gui/container/generic_54.png"),
    ("crafting_table", "minecraft/textures/gui/container/crafting_table.png"),
    ("furnace", "minecraft/textures/gui/container/furnace.png"),
    ("hopper", "minecraft/textures/gui/container/hopper.png"),
    ("dispenser", "minecraft/textures/gui/container/dispenser.png"),
    ("brewing_stand", "minecraft/textures/gui/container/brewing_stand.png"),
    ("enchanting_table", "minecraft/textures/gui/container/enchanting_table.png"),
    ("anvil", "minecraft/textures/gui/container/anvil.png"),
    ("beacon", "minecraft/textures/gui/container/beacon.png"),
    ("villager", "minecraft/textures/gui/container/villager.png"),
    ("widgets", "minecraft/textures/gui/widgets.png"),
    ("icons", "minecraft/textures/gui/icons.png"),
];

pub fn build_gui_atlas(assets: &Assets) -> GuiAtlas {
    let mut loaded: Vec<(&'static str, Image)> = Vec::new();
    for (name, path) in GUI_SHEETS {
        if let Some(image) = assets
            .read(path)
            .and_then(|bytes| crate::assets::decode_png_public(&bytes).ok())
        {
            loaded.push((name, image));
        }
    }

    let width = loaded.iter().map(|(_, i)| i.width).max().unwrap_or(176).next_power_of_two().max(176);
    let height: u32 = loaded.iter().map(|(_, i)| i.height + 2).sum::<u32>().next_power_of_two();
    let mut pixels = vec![0u8; (width * height * 4) as usize];
    let mut rects = HashMap::new();
    let mut y = 0u32;

    for (name, image) in &loaded {
        for dy in 0..image.height {
            for dx in 0..image.width {
                let si = ((dy * image.width + dx) * 4) as usize;
                let di = (((y + dy) * width + dx) * 4) as usize;
                if si + 3 < image.pixels.len() && di + 3 < pixels.len() {
                    pixels[di..di + 4].copy_from_slice(&image.pixels[si..si + 4]);
                }
            }
        }
        let inset = 0.0;
        rects.insert(
            *name,
            Rect {
                u0: 0.0 + inset,
                v0: y as f32 / height as f32 + inset,
                u1: image.width as f32 / width as f32 - inset,
                v1: (y + image.height) as f32 / height as f32 - inset,
                x: 0,
                y,
                w: image.width,
                h: image.height,
            },
        );
        y += image.height + 2;
    }

    GuiAtlas { width, height, pixels, rects }
}

impl GuiAtlas {
    /// UV rectangle of a sub-region of a sheet, in sheet pixel coordinates.
    pub fn sub_rect(&self, name: &str, x: u32, y: u32, w: u32, h: u32) -> Option<[f32; 4]> {
        let rect = self.rects.get(name)?;
        let base_x = rect.x as f32;
        let base_y = rect.y as f32;
        Some([
            (base_x + x as f32) / self.width as f32,
            (base_y + y as f32) / self.height as f32,
            (base_x + (x + w) as f32) / self.width as f32,
            (base_y + (y + h) as f32) / self.height as f32,
        ])
    }
}

/// Item sprites for everything that is not a block.
///
/// The id -> texture table is the 1.8 registry; ids that are missing simply
/// draw no icon, so a wrong entry can never break a window.
pub struct ItemAtlas {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
    pub cell: u32,
    pub rects: HashMap<&'static str, Rect>,
}

pub fn build_item_atlas(assets: &Assets) -> ItemAtlas {
    let mut loaded: Vec<(&'static str, Image)> = Vec::new();
    let mut seen: HashMap<&'static str, ()> = HashMap::new();
    for (_, name) in ITEM_TEXTURES {
        if seen.insert(name, ()).is_some() {
            continue;
        }
        let path = format!("minecraft/textures/items/{name}.png");
        let image = match assets.read(&path) {
            Some(bytes) => match crate::assets::decode_png_public(&bytes) {
                Ok(image) => image,
                Err(e) => {
                    log::warn!("item sprite {name}: {e}");
                    missing_texture()
                }
            },
            None => {
                log::debug!("item sprite missing from the package: {path}");
                missing_texture()
            }
        };
        loaded.push((name, image));
    }

    let cell = loaded.iter().map(|(_, i)| i.width.max(1)).max().unwrap_or(16).clamp(16, 64);
    let columns = ((loaded.len() as f32).sqrt().ceil() as u32).max(1).next_power_of_two();
    let rows = (loaded.len() as u32).div_ceil(columns).max(1);
    let width = (columns * cell).next_power_of_two();
    let height = (rows * cell).next_power_of_two();

    let mut pixels = vec![0u8; (width * height * 4) as usize];
    let mut rects = HashMap::new();

    for (index, (name, image)) in loaded.iter().enumerate() {
        let x = (index as u32 % columns) * cell;
        let y = (index as u32 / columns) * cell;
        // Animated sprites (compass, clock, ...) are vertical strips of square
        // frames; only the first frame belongs in the icon atlas. Sampling the
        // whole strip lands on the transparent rows between frames.
        let src_height = if image.height > image.width { image.width } else { image.height };
        for dy in 0..cell {
            let sy = dy * src_height / cell;
            for dx in 0..cell {
                let sx = dx * image.width / cell;
                let si = ((sy * image.width + sx) * 4) as usize;
                let di = (((y + dy) * width + x + dx) * 4) as usize;
                if si + 3 < image.pixels.len() && di + 3 < pixels.len() {
                    pixels[di..di + 4].copy_from_slice(&image.pixels[si..si + 4]);
                }
            }
        }
        let inset = 0.5 / width as f32;
        rects.insert(
            *name,
            Rect {
                u0: x as f32 / width as f32 + inset,
                v0: y as f32 / height as f32 + inset,
                u1: (x + cell) as f32 / width as f32 - inset,
                v1: (y + cell) as f32 / height as f32 - inset,
                x,
                y,
                w: cell,
                h: cell,
            },
        );
    }

    ItemAtlas { width, height, pixels, cell, rects }
}

impl ItemAtlas {
    pub fn uv(&self, name: &str) -> Option<[f32; 4]> {
        self.rects.get(name).map(|r| [r.u0, r.v0, r.u1, r.v1])
    }

    /// Icon for an item stack, honouring the damage-value variants.
    pub fn icon(&self, item_id: i16, damage: i16) -> Option<[f32; 4]> {
        let name = item_texture(item_id, damage)?;
        self.uv(name)
    }
}

/// 1.8 item id -> sprite name (the registry order of `Items`).
pub const ITEM_TEXTURES: &[(i16, &str)] = &[
    (256, "iron_shovel"),
    (257, "iron_pickaxe"),
    (258, "iron_axe"),
    (259, "flint_and_steel"),
    (260, "apple"),
    (261, "bow_standby"),
    (262, "arrow"),
    (263, "coal"),
    (264, "diamond"),
    (265, "iron_ingot"),
    (266, "gold_ingot"),
    (267, "iron_sword"),
    (268, "wood_sword"),
    (269, "wood_shovel"),
    (270, "wood_pickaxe"),
    (271, "wood_axe"),
    (272, "stone_sword"),
    (273, "stone_shovel"),
    (274, "stone_pickaxe"),
    (275, "stone_axe"),
    (276, "diamond_sword"),
    (277, "diamond_shovel"),
    (278, "diamond_pickaxe"),
    (279, "diamond_axe"),
    (280, "stick"),
    (281, "bowl"),
    (282, "mushroom_stew"),
    (283, "gold_sword"),
    (284, "gold_shovel"),
    (285, "gold_pickaxe"),
    (286, "gold_axe"),
    (287, "string"),
    (288, "feather"),
    (289, "gunpowder"),
    (290, "wood_hoe"),
    (291, "stone_hoe"),
    (292, "iron_hoe"),
    (293, "diamond_hoe"),
    (294, "gold_hoe"),
    (295, "seeds_wheat"),
    (296, "wheat"),
    (297, "bread"),
    (298, "leather_helmet"),
    (299, "leather_chestplate"),
    (300, "leather_leggings"),
    (301, "leather_boots"),
    (302, "chainmail_helmet"),
    (303, "chainmail_chestplate"),
    (304, "chainmail_leggings"),
    (305, "chainmail_boots"),
    (306, "iron_helmet"),
    (307, "iron_chestplate"),
    (308, "iron_leggings"),
    (309, "iron_boots"),
    (310, "diamond_helmet"),
    (311, "diamond_chestplate"),
    (312, "diamond_leggings"),
    (313, "diamond_boots"),
    (314, "gold_helmet"),
    (315, "gold_chestplate"),
    (316, "gold_leggings"),
    (317, "gold_boots"),
    (318, "flint"),
    (319, "porkchop_raw"),
    (320, "porkchop_cooked"),
    (321, "painting"),
    (322, "apple_golden"),
    (323, "sign"),
    (324, "door_wood"),
    (325, "bucket_empty"),
    (326, "bucket_water"),
    (327, "bucket_lava"),
    (328, "minecart_normal"),
    (329, "saddle"),
    (330, "door_iron"),
    (331, "redstone_dust"),
    (332, "snowball"),
    (333, "boat"),
    (334, "leather"),
    (335, "bucket_milk"),
    (336, "brick"),
    (337, "clay_ball"),
    (338, "reeds"),
    (339, "paper"),
    (340, "book_normal"),
    (341, "slimeball"),
    (342, "minecart_chest"),
    (343, "minecart_furnace"),
    (344, "egg"),
    (345, "compass"),
    (346, "fishing_rod_uncast"),
    (347, "clock"),
    (348, "glowstone_dust"),
    (349, "fish_cod_raw"),
    (350, "fish_cod_cooked"),
    (351, "dye_powder_red"),
    (352, "bone"),
    (353, "sugar"),
    (354, "cake"),
    (355, "bed"),
    (356, "repeater"),
    (357, "cookie"),
    (358, "map_filled"),
    (359, "shears"),
    (360, "melon"),
    (361, "seeds_pumpkin"),
    (362, "seeds_melon"),
    (363, "beef_raw"),
    (364, "beef_cooked"),
    (365, "chicken_raw"),
    (366, "chicken_cooked"),
    (367, "rotten_flesh"),
    (368, "ender_pearl"),
    (369, "blaze_rod"),
    (370, "ghast_tear"),
    (371, "gold_nugget"),
    (372, "nether_wart"),
    (373, "potion_bottle_drinkable"),
    (374, "potion_bottle_empty"),
    (375, "spider_eye"),
    (376, "spider_eye_fermented"),
    (377, "blaze_powder"),
    (378, "magma_cream"),
    (379, "brewing_stand"),
    (380, "cauldron"),
    (381, "ender_eye"),
    (382, "melon_speckled"),
    (383, "spawn_egg"),
    (384, "experience_bottle"),
    (385, "fireworks"),
    (386, "fireworks_charge"),
    (387, "comparator"),
    (388, "netherbrick"),
    (389, "quartz"),
    (390, "minecart_tnt"),
    (391, "minecart_hopper"),
];

/// Sprite for a stack, resolving the damage-value variants 1.8 uses for dyes,
/// fish, coal and potions.
pub fn item_texture(item_id: i16, damage: i16) -> Option<&'static str> {
    match item_id {
        263 if damage == 1 => Some("charcoal"),
        322 if damage == 1 => Some("apple_golden"),
        349 => Some(match damage {
            1 => "fish_salmon_raw",
            2 => "fish_clownfish_raw",
            3 => "fish_pufferfish_raw",
            _ => "fish_cod_raw",
        }),
        350 => Some(match damage {
            1 => "fish_salmon_cooked",
            _ => "fish_cod_cooked",
        }),
        351 => Some(match damage {
            0 => "dye_powder_black",
            1 => "dye_powder_red",
            2 => "dye_powder_green",
            3 => "dye_powder_brown",
            4 => "dye_powder_blue",
            5 => "dye_powder_purple",
            6 => "dye_powder_cyan",
            7 => "dye_powder_silver",
            8 => "dye_powder_gray",
            9 => "dye_powder_pink",
            10 => "dye_powder_lime",
            11 => "dye_powder_yellow",
            12 => "dye_powder_light_blue",
            13 => "dye_powder_magenta",
            14 => "dye_powder_orange",
            _ => "dye_powder_white",
        }),
        373 if damage >= 16384 => Some("potion_bottle_splash"),
        _ => ITEM_TEXTURES
            .iter()
            .find(|(id, _)| *id == item_id)
            .map(|(_, name)| *name),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn item_ids_resolve_to_sprite_names() {
        assert_eq!(item_texture(1, 0), None, "blocks are not item sprites");
        assert_eq!(item_texture(276, 0), Some("diamond_sword"));
        assert_eq!(item_texture(345, 0), Some("compass"));
        assert_eq!(item_texture(263, 0), Some("coal"));
        assert_eq!(item_texture(263, 1), Some("charcoal"));
        assert_eq!(item_texture(351, 14), Some("dye_powder_orange"));
        assert_eq!(item_texture(349, 2), Some("fish_clownfish_raw"));
        assert_eq!(item_texture(400, 0), None, "unknown ids draw nothing");
    }
}
